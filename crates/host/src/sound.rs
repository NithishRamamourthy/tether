//! Sends what this machine plays.

use crate::Result;
use crate::recording::{self, Heard};
use crate::shared::Shared;
use crate::speaker;
use audio::capture::Problem;
use media::opus::Encoder;
use proto::wire::Control;
use std::time::Duration;
use stream::outgoing::SoundPackets;
use tokio::sync::mpsc::UnboundedSender;

/// Without a sign of life for this long, sending is pointless.
const SILENCE_LIMIT: Duration = Duration::from_millis(1500);
/// How soon it notices the end of the session.
const WAIT: Duration = Duration::from_millis(50);

pub fn run(shared: &Shared, say: &UnboundedSender<Control>) -> Result<()> {
    if !shared.start.audio {
        return Ok(());
    }
    let mut encoder = Encoder::new()?;
    let mut packets = SoundPackets::default();
    // Not every program moves to the virtual speaker when it is playing already, so the recording
    // still covers all devices first.
    speaker::open(shared);
    let listener = recording::listen()?;
    while !shared.stopping() {
        let (slice, time) = match listener.heard.recv_timeout(WAIT) {
            Ok(Heard::Slice(slice, time)) => (slice, time),
            Ok(Heard::Problem(problem)) => {
                // Otherwise the viewer hears nothing and cannot know why.
                let _ = say.send(Control::Notice(words(problem)));
                continue;
            }
            Err(_) => continue,
        };
        if shared.silence().is_none_or(|t| t > SILENCE_LIMIT) {
            continue;
        }
        // Missing sound is no reason to end the session.
        let Ok(current) = encoder.encode(&slice) else {
            continue;
        };
        packets.send(shared, current, time);
    }
    Ok(())
}

fn words(problem: Problem) -> String {
    match problem {
        Problem::NoOutput => speaker::advice().into(),
        Problem::Failed(error) => {
            format!("The other device's sound cannot be recorded: {error}")
        }
        Problem::Silent { mute: true } => "The other device is muted, and Windows there records \
                                           its sound only while it is not. Turn up its volume."
            .into(),
        Problem::Silent { mute: false } => "Something plays on the other device, but Windows \
                                            there does not let it be recorded. It may be \
                                            protected against copying."
            .into(),
    }
}
