//! Decodes with MediaCodec, straight onto the surface.
//!
//! One thread fills the decoder and another shows what comes out, so that neither waits for the
//! other. If two pictures are ready at once, only the newer one is shown.

use crate::lock;
use crate::play::Shared;
use ndk::media::media_codec::{
    DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection,
};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;
use proto::wire::VideoCodec;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use stream::assembler::Frame;
use stream::clock;
use stream::handoff::Taken;

const POLL: Duration = Duration::from_millis(100);
const SHOW_POLL: Duration = Duration::from_millis(20);
/// A decoder that takes nothing for this long is stuck.
const PATIENCE: u32 = 20;
/// Every chip maker has its own word for it, and ignores the others'.
const LOW_DELAY: [(&str, i32); 6] = [
    ("low-latency", 1),
    ("vendor.qti-ext-dec-low-latency.enable", 1),
    ("vendor.qti-ext-dec-picture-order.enable", 1),
    (
        "vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req",
        1,
    ),
    ("vendor.rtc-ext-dec-low-latency.enable", 1),
    ("vendor.low-latency.enable", 1),
];

/// A decoder that one thread fills and another empties.
struct Codec(MediaCodec);

// SAFETY: Android allows calls to one codec from several threads, and locks inside. The callbacks,
// which are the part that is not `Sync`, are never set here.
unsafe impl Send for Codec {}
// SAFETY: As above.
unsafe impl Sync for Codec {}

impl std::ops::Deref for Codec {
    type Target = MediaCodec;

    fn deref(&self) -> &MediaCodec {
        &self.0
    }
}

struct Decoder {
    codec: Arc<Codec>,
    size: (u16, u16),
    hdr: bool,
    stop: Arc<AtomicBool>,
    show: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(show) = self.show.take() {
            let _ = show.join();
        }
        let _ = self.codec.stop();
    }
}

/// Runs until the session ends.
pub fn run(shared: &Arc<Shared>, window: &NativeWindow) {
    let mut decoder: Option<Decoder> = None;
    let mut failures = 0;
    while !shared.stopping() {
        let frames = match shared.frames.take_all(POLL) {
            Taken::Items(frames) => frames,
            Taken::TimedOut => continue,
            Taken::Closed => break,
        };
        for arrived in frames {
            let frame = arrived.frame;
            let size = (frame.header.width, frame.header.height);
            if frame.header.keyframe
                && decoder
                    .as_ref()
                    .is_none_or(|d| (d.size, d.hdr) != (size, is_ten_bit(&frame.data)))
            {
                // The surface takes only one decoder at a time.
                drop(decoder.take());
                match open(shared, window, &frame) {
                    Ok(new) => decoder = Some(new),
                    Err(error) => return shared.fail(&error),
                }
                shared.picture_is(size);
                lock(&shared.stats).clear();
            }
            let id = frame.id.into();
            let fed = decoder.as_ref().is_some_and(|d| {
                lock(&shared.stats).arrived(&arrived.times, id, frame.data.len());
                feed(shared, &d.codec, &frame)
            });
            if fed {
                failures = 0;
                continue;
            }
            // Begin again with the next keyframe.
            decoder = None;
            failures += 1;
            if failures > 5 {
                return shared.fail("This device cannot decode the video.");
            }
            if let Some(link) = shared.link() {
                link.rejected(id);
            }
        }
    }
}

fn open(shared: &Arc<Shared>, window: &NativeWindow, frame: &Frame) -> Result<Decoder, String> {
    let wishes = &shared.wishes;
    let mime = match wishes.codec {
        VideoCodec::Hevc => "video/hevc",
        VideoCodec::Av1 => "video/av01",
        VideoCodec::H264 => "video/avc",
    };
    let size = (frame.header.width, frame.header.height);
    let hdr = is_ten_bit(&frame.data);
    let mut problem = "This device has no decoder for the video.".to_string();
    // Some decoders refuse words that they do not know, although they should not.
    for eager in [true, false] {
        let named = MediaCodec::from_codec_name(&wishes.decoder);
        let Some(codec) = named.or_else(|| MediaCodec::from_decoder_type(mime)) else {
            continue;
        };
        let mut format = MediaFormat::new();
        format.set_str("mime", mime);
        format.set_i32("width", size.0.into());
        format.set_i32("height", size.1.into());
        format.set_i32("max-input-size", 4 << 20);
        if wishes.codec == VideoCodec::Hevc {
            format.set_buffer("csd-0", parameter_sets(&frame.data));
        }
        if hdr {
            // BT.2020, PQ and the limited range, as MediaFormat numbers them.
            format.set_i32("color-standard", 6);
            format.set_i32("color-transfer", 6);
            format.set_i32("color-range", 2);
        }
        if eager {
            format.set_i32("priority", 0);
            format.set_i32("operating-rate", i16::MAX.into());
            for (name, value) in LOW_DELAY {
                format.set_i32(name, value);
            }
        }
        let started = codec
            .configure(&format, Some(window), MediaCodecDirection::Decoder)
            .and_then(|()| codec.start());
        if let Err(error) = started {
            problem = format!("The video decoder did not start: {error}");
            continue;
        }
        let (codec, stop) = (Arc::new(Codec(codec)), Arc::new(AtomicBool::new(false)));
        let show = std::thread::Builder::new().name("show".into()).spawn({
            let (shared, codec, stop) = (shared.clone(), codec.clone(), stop.clone());
            move || show(&shared, &codec, &stop)
        });
        return Ok(Decoder {
            codec,
            size,
            hdr,
            stop,
            show: Some(show.map_err(|error| error.to_string())?),
        });
    }
    Err(problem)
}

fn feed(shared: &Shared, codec: &MediaCodec, frame: &Frame) -> bool {
    for _ in 0..PATIENCE {
        if shared.stopping() {
            return true;
        }
        match codec.dequeue_input_buffer(SHOW_POLL) {
            Ok(DequeuedInputBufferResult::Buffer(mut buffer)) => {
                let room = buffer.buffer_mut();
                let Some(room) = room.get_mut(..frame.data.len()) else {
                    return false;
                };
                for (to, &from) in room.iter_mut().zip(&frame.data) {
                    to.write(from);
                }
                // The id takes the place of a time, and comes out again with the picture.
                let id = u64::from(frame.id);
                return codec
                    .queue_input_buffer(buffer, 0, frame.data.len(), id, 0)
                    .is_ok();
            }
            Ok(DequeuedInputBufferResult::TryAgainLater) => {}
            Err(_) => return false,
        }
    }
    false
}

fn show(shared: &Shared, codec: &MediaCodec, stop: &AtomicBool) {
    while !stop.load(Relaxed) {
        let mut newest = None;
        let mut wait = SHOW_POLL;
        loop {
            match codec.dequeue_output_buffer(wait) {
                Ok(DequeuedOutputBufferInfoResult::Buffer(buffer)) => {
                    if let Some(old) = newest.replace(buffer) {
                        let _ = codec.release_output_buffer(old, false);
                    }
                    wait = Duration::ZERO;
                }
                Ok(DequeuedOutputBufferInfoResult::TryAgainLater) => break,
                Ok(_) => {}
                Err(_) => {
                    // The other thread notices as well, and starts anew.
                    std::thread::sleep(SHOW_POLL);
                    break;
                }
            }
        }
        if let Some(buffer) = newest {
            let id = buffer.info().presentation_time_us() as u64;
            let now = clock::now();
            // With a time, Android drops a picture that a newer one overtakes before the display
            // takes it. Without one it shows them all, each one refresh later than need be.
            let released = match shared.android_time(now) {
                Some(time) => codec.release_output_buffer_at_time(buffer, time),
                None => codec.release_output_buffer(buffer, true),
            };
            if released.is_ok() {
                lock(&shared.stats).shown(id, now);
                lock(&shared.phase).ready(now);
                shared.first_picture();
            }
        }
    }
}

/// Whether an HEVC keyframe is of the profile Main 10. Tether sends that for HDR only.
fn is_ten_bit(data: &[u8]) -> bool {
    let set = data
        .windows(4)
        .position(|w| w[..3] == [0, 0, 1] && w[3] >> 1 & 0x3f == 33);
    // After the start code come two bytes of header, one with other things, and the profile.
    set.and_then(|at| data.get(at + 6))
        .is_some_and(|profile| profile & 0x1f == 2)
}

/// The part of a keyframe before the picture itself: the video, sequence and picture parameter
/// sets, which some decoders want in advance.
fn parameter_sets(data: &[u8]) -> &[u8] {
    let mut end = 0;
    let mut at = 0;
    while let Some(next) = data[at..].windows(3).position(|w| w == [0, 0, 1]) {
        let start = at + next;
        let Some(&header) = data.get(start + 3) else {
            break;
        };
        // A start code may have one more zero in front.
        let before = start - usize::from(start > 0 && data[start - 1] == 0);
        if !(32..=35).contains(&(header >> 1 & 0x3f)) {
            return &data[..before];
        }
        at = start + 3;
        end = data.len();
    }
    &data[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_is_seen_in_the_sequence_parameters() {
        let keyframe = |profile| {
            let video = [0, 0, 0, 1, 0x40, 1, 0x0c, 1, 2];
            let sequence = [0, 0, 0, 1, 0x42, 1, 1, profile, 0x60];
            [video, sequence].concat()
        };
        assert!(!is_ten_bit(&keyframe(0x01)));
        // The high tier has a bit of its own.
        assert!(is_ten_bit(&keyframe(0x22)));
        assert!(!is_ten_bit(&[0, 0, 1, 0x42]));
    }
}
