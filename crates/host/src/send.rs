//! Splits compressed frames into packets and spreads them out a little.

use crate::Result;
use crate::shared::{Shared, lock};
use media::handoff::Taken;
use media::{Codec, EncodedFrame};
use net::media::Batch;
use proto::fec::Splitter;
use proto::packet::{Kind, MAX_DATAGRAM};
use proto::wire::{VideoCodec, VideoHeader};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

/// Packets that may leave back to back. Longer bursts overflow small buffers in Wi-Fi access
/// points and switches.
const BURST: u32 = 8;

pub fn run(shared: &Shared) -> Result<()> {
    let mut splitter = Splitter::new();
    let mut message = Vec::new();
    loop {
        match shared.frames.take_all(Duration::from_millis(100)) {
            Taken::Items(frames) => {
                for frame in frames {
                    send(shared, &mut splitter, &mut message, &frame)?;
                }
            }
            Taken::TimedOut => {}
            Taken::Closed => return Ok(()),
        }
    }
}

fn send(
    shared: &Shared,
    splitter: &mut Splitter,
    message: &mut Vec<u8>,
    frame: &EncodedFrame,
) -> Result<()> {
    let header = VideoHeader {
        codec: match frame_codec(shared) {
            Codec::Hevc => VideoCodec::Hevc,
            Codec::Av1 => VideoCodec::Av1,
        },
        keyframe: frame.keyframe,
        width: frame.size.width as u16,
        height: frame.size.height as u16,
        composed: frame.times.composed,
        captured: frame.times.captured,
        encoded: frame.times.encoded,
    };
    message.clear();
    header.write(message);
    message.extend(&frame.data);

    let (gap, parity) = {
        let rate = lock(&shared.rate);
        (
            packet_gap(rate.bitrate(), rate.loss()),
            rate.parity_percent(),
        )
    };
    let start = Instant::now();
    let mut sent = 0;
    let mut batch = Batch::default();
    splitter.split(frame.id as u32, message, parity, |payload| {
        if sent % BURST == 0 {
            shared.sender.flush(&mut batch);
            // Too short for `sleep`. A 40 kB frame takes under a millisecond in all.
            let due = start + gap * sent;
            while Instant::now() < due {
                std::hint::spin_loop();
            }
        }
        sent += 1;
        shared.sender.send_later(Kind::Video, payload, &mut batch)
    })?;
    shared.sender.flush(&mut batch);
    // Only now, or the viewer would take packets that are still to come for lost ones.
    shared.last_frame.store(frame.id as u32, Relaxed);
    Ok(())
}

fn frame_codec(shared: &Shared) -> Codec {
    match shared.start.codec {
        VideoCodec::Hevc => Codec::Hevc,
        VideoCodec::Av1 => Codec::Av1,
    }
}

/// Close to the speed of a gigabit cable, so that pacing adds little delay. If packets get lost,
/// bursts may be the reason, so spread them further.
fn packet_gap(bitrate: u64, loss: f64) -> Duration {
    let bps = if loss < 0.003 {
        800_000_000
    } else {
        (bitrate * 6).clamp(200_000_000, 800_000_000)
    };
    Duration::from_nanos(MAX_DATAGRAM as u64 * 8 * 1_000_000_000 / bps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacing_delays_a_normal_frame_by_little() {
        // 2880x1800 at 90 fps and 47 Mbit/s is about 60 packets per frame.
        assert!(packet_gap(47_000_000, 0.0) * 60 < Duration::from_micros(750));
        assert!(packet_gap(47_000_000, 0.02) * 60 < Duration::from_micros(2100));
        // A keyframe at a low bitrate stays under half a frame time at 60 fps.
        assert!(packet_gap(5_000_000, 0.02) * 100 < Duration::from_millis(8));
    }
}
