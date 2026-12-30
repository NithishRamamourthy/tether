//! Handles what the viewer sends.

use crate::Result;
use crate::desktop::Follower;
use crate::hearing::Hearing;
use crate::shared::{Shared, lock};
use crate::window::Gate;
use input::{Inbox, Injector, Pads};
use net::media::MediaReceiver;
use proto::packet::Kind;
use proto::wire::{AudioPacket, Control, InputEvent, InputPacket, Report, Shift};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

const TIMEOUT: Duration = Duration::from_millis(100);
/// Let go of all keys if the viewer is silent for this long. It reports 40 times a second.
const RELEASE_AFTER: Duration = Duration::from_millis(700);

pub fn run(
    shared: &Shared,
    mut receiver: MediaReceiver,
    say: UnboundedSender<Control>,
) -> Result<()> {
    receiver.set_timeout(TIMEOUT)?;
    let mut inbox = Inbox::default();
    // Dropping it, however this function ends, releases what is held.
    let mut injector = Injector::default();
    let mut pads = Pads::new(move |message| {
        let _ = say.send(message);
    });
    let mut gate: Option<Gate> = None;
    let mut desktop = Follower::default();
    let mut hearing = Hearing::default();
    while !shared.stopping() {
        let Some(packet) = receiver.receive()? else {
            if shared.silence().is_some_and(|t| t > RELEASE_AFTER) {
                desktop.follow();
                injector.release_all();
                pads.let_go(true);
            }
            continue;
        };
        shared.heard_now();
        injector.go_on();
        pads.let_go(false);
        // The peer is paired, but a malformed message is still only ignored.
        match packet.kind {
            Kind::Audio if !shared.options.view_only => {
                if let Ok(packet) = AudioPacket::parse(packet.payload) {
                    hearing.push(&packet);
                }
            }
            Kind::Report => {
                hearing.check();
                if let Ok(report) = Report::parse(packet.payload) {
                    shared.reported(&report);
                    shared.send_status();
                }
            }
            Kind::Shift => {
                if let Ok(Shift(shift)) = Shift::parse(packet.payload) {
                    shared.shift.store(shift, Relaxed);
                }
            }
            Kind::Limit => shared.limited(packet.payload),
            Kind::Input => {
                if let Ok(packet) = InputPacket::parse(packet.payload)
                    // Without it the viewer repeats the events later.
                    && let Some(display) = *lock(&shared.display)
                {
                    desktop.follow();
                    let window = shared.window();
                    if gate.as_ref().map(Gate::window) != window {
                        gate = window.map(Gate::new);
                    }
                    for &event in inbox.accept(&packet) {
                        match event {
                            _ if shared.options.view_only => {}
                            InputEvent::Pad { pad, change } => pads.apply(pad, change),
                            // What would land elsewhere is dropped.
                            _ if gate.as_mut().is_some_and(|g| !g.lets(event, display)) => {}
                            _ => injector.apply(event, display),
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
