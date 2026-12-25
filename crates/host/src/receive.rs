//! Handles what the viewer sends.

use crate::Result;
use crate::desktop::Follower;
use crate::shared::{Shared, lock};
use input::{Inbox, Injector};
use net::media::MediaReceiver;
use proto::packet::Kind;
use proto::wire::{InputPacket, Report};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(100);
/// Let go of all keys if the viewer is silent for this long. It reports 40 times a second.
const RELEASE_AFTER: Duration = Duration::from_millis(700);

pub fn run(shared: &Shared, mut receiver: MediaReceiver) -> Result<()> {
    receiver.set_timeout(TIMEOUT)?;
    let mut inbox = Inbox::default();
    // Dropping it, however this function ends, releases what is held.
    let mut injector = Injector::default();
    let mut desktop = Follower::default();
    while !shared.stopping() {
        let Some(packet) = receiver.receive()? else {
            if shared.silence().is_some_and(|t| t > RELEASE_AFTER) {
                desktop.follow();
                injector.release_all();
            }
            continue;
        };
        shared.heard_now();
        // The peer is paired, but a malformed message is still only ignored.
        match packet.kind {
            Kind::Report => {
                if let Ok(report) = Report::parse(packet.payload) {
                    shared.reported(&report);
                    shared.send_status();
                }
            }
            Kind::Input => {
                if let Ok(packet) = InputPacket::parse(packet.payload)
                    // Without it the viewer repeats the events later.
                    && let Some(display) = *lock(&shared.display)
                {
                    desktop.follow();
                    for &event in inbox.accept(&packet) {
                        if !shared.options.view_only {
                            injector.apply(event, display);
                        }
                    }
                    shared.next_input.store(inbox.next, Relaxed);
                    shared.send_status();
                }
            }
            _ => {}
        }
    }
    Ok(())
}
