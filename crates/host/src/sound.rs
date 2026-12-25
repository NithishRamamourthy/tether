//! Sends what this machine plays.

use crate::Result;
use crate::shared::Shared;
use crate::speaker;
use audio::capture::Problem;
use media::opus::Encoder;
use proto::packet::Kind;
use proto::wire::{AudioPacket, Control};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// Without a sign of life for this long, sending is pointless.
const SILENCE_LIMIT: Duration = Duration::from_millis(1500);

pub fn run(shared: &Shared, say: &UnboundedSender<Control>) -> Result<()> {
    if !shared.start.audio {
        return Ok(());
    }
    let mut encoder = Encoder::new()?;
    let mut number = 0u32;
    let mut previous = Vec::new();
    let mut payload = Vec::new();
    // Not every program moves to the virtual speaker when it is playing already, so the recording
    // still covers all devices first.
    speaker::open(shared);
    audio::capture::run(
        || shared.stopping(),
        |slice, time| {
            if shared.silence().is_none_or(|t| t > SILENCE_LIMIT) {
                return;
            }
            // Missing sound is no reason to end the session.
            let Ok(current) = encoder.encode(slice) else {
                return;
            };
            if current.is_empty() || current.len() > AudioPacket::MAX_SLICE {
                return;
            }
            payload.clear();
            AudioPacket {
                number,
                time,
                current: &current,
                previous: &previous,
            }
            .write(&mut payload);
            // Fails only when the key derivation does; the video thread reports that.
            let _ = shared.sender.send(Kind::Audio, &payload);
            number = number.wrapping_add(1);
            previous = current;
        },
        // Otherwise the viewer hears nothing and cannot know why.
        |problem| {
            let _ = say.send(Control::Notice(match problem {
                Problem::NoOutput => speaker::advice().into(),
                Problem::Failed(error) => {
                    format!("The other device's sound cannot be recorded: {error}")
                }
                Problem::Silent { mute: true } => "The other device is muted, and Windows there \
                                                   records its sound only while it is not. \
                                                   Turn up its volume."
                    .into(),
                Problem::Silent { mute: false } => "Something plays on the other device, but \
                                                    Windows there does not let it be recorded. \
                                                    It may be protected against copying."
                    .into(),
            }));
        },
    );
    Ok(())
}
