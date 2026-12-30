//! Sends this machine's microphone to the host.

use crate::Viewer;
use media::opus::Encoder;
use std::sync::Arc;
use stream::link::Link;
use stream::outgoing::SoundPackets;

pub const NOWHERE: &str = "The other device has no virtual microphone, so its programs cannot hear \
                           you. Steam brings one: stream a game from there once with Remote Play.";

/// Runs until the link ends.
pub fn start(viewer: Arc<Viewer>, link: Arc<Link>) -> std::io::Result<()> {
    let work = move || {
        let Ok(mut encoder) = Encoder::new() else {
            return;
        };
        let mut packets = SoundPackets::default();
        audio::listen::run(
            || link.is_over(),
            |slice, time| {
                if let Ok(current) = encoder.encode(slice) {
                    link.speak(&mut packets, current, time);
                }
            },
            |error| viewer.notice(&format!("This device's microphone does not work: {error}")),
        );
    };
    let thread = std::thread::Builder::new().name("microphone".into());
    thread.spawn(work).map(drop)
}
