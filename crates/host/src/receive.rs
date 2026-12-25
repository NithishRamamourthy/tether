//! Handles what the viewer sends.

use crate::Result;
use crate::shared::Shared;
use net::media::MediaReceiver;
use proto::packet::Kind;
use proto::wire::Report;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(100);

pub fn run(shared: &Shared, mut receiver: MediaReceiver) -> Result<()> {
    receiver.set_timeout(TIMEOUT)?;
    while !shared.stopping() {
        let Some(packet) = receiver.receive()? else {
            continue;
        };
        shared.heard_now();
        // The peer is paired, but a malformed message is still only ignored.
        if packet.kind == Kind::Report
            && let Ok(report) = Report::parse(packet.payload)
        {
            shared.reported(&report);
            shared.send_status();
        }
    }
    Ok(())
}
