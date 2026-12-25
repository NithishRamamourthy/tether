//! Sends what this machine plays.

use crate::Result;
use crate::shared::Shared;
use media::opus::Encoder;
use proto::packet::Kind;
use proto::wire::AudioPacket;
use std::time::Duration;

/// Without a sign of life for this long, sending is pointless.
const SILENCE_LIMIT: Duration = Duration::from_millis(1500);

pub fn run(shared: &Shared) -> Result<()> {
    if !shared.start.audio {
        return Ok(());
    }
    let mut encoder = Encoder::new()?;
    let mut number = 0u32;
    let mut previous = Vec::new();
    let mut payload = Vec::new();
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
    );
    Ok(())
}
