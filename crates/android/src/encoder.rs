//! The phone's encoder: MediaCodec, which takes its pictures from a surface.
//!
//! Kotlin lets a virtual display draw onto the surface. Everything else happens
//! here, on the video thread of [`stream::serve`].

use ndk::media::media_codec::{
    DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection, OutputBuffer,
};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;
use proto::wire::VideoCodec;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use stream::clock;
use stream::picture::{EncodedFrame, FrameTimes, Size};
use stream::serve::{Encoder, Problem, Wish};
use stream::still::Still;

/// `COLOR_FormatSurface`.
const FROM_SURFACE: i32 = 0x7f00_0789;
/// `BITRATE_MODE_CBR`.
const CONSTANT: i32 = 2;
/// A still screen draws nothing. Repeating it makes it sharp. Android does so ten times, and then
/// [`Still`] takes over.
const REPEAT_US: i64 = 50_000;
const KEYFRAME: u32 = 1;
const PARAMETERS: u32 = 2;
/// Encoders want even sides.
const ALIGN: u32 = 2;

/// The size of what is recorded. Kotlin sets it when the phone is turned.
#[derive(Clone)]
pub struct Turning(Arc<AtomicU64>);

impl Turning {
    pub fn new(size: Size) -> Self {
        let turning = Self(Arc::default());
        turning.set(size);
        turning
    }

    pub fn set(&self, size: Size) {
        let even = |side: u32| u64::from((side.clamp(16, 8192) / ALIGN) * ALIGN);
        self.0
            .store(even(size.width) << 32 | even(size.height), Relaxed);
    }

    fn get(&self) -> Size {
        let both = self.0.load(Relaxed);
        Size {
            width: (both >> 32) as u32,
            height: both as u32,
        }
    }
}

/// Gets each new surface to draw on, with its size. The one before is no longer used.
type Place = Box<dyn FnMut(NativeWindow, Size) -> Result<(), Problem>>;

pub struct PhoneEncoder {
    codec: Option<MediaCodec>,
    /// What was asked for, and what the encoder takes: some take only small pictures.
    asked: Size,
    size: Size,
    turning: Turning,
    wish: Wish,
    bitrate: u64,
    place: Place,
    still: Still,
    /// The video, sequence and picture parameter sets. They come once, but every keyframe needs
    /// them.
    parameters: Vec<u8>,
}

impl PhoneEncoder {
    /// `place` is called at once, and again whenever the phone has been turned.
    pub fn new(
        wish: &Wish,
        turning: Turning,
        place: impl FnMut(NativeWindow, Size) -> Result<(), Problem> + 'static,
    ) -> Result<Self, Problem> {
        if wish.codec != VideoCodec::Hevc {
            return Err("This device sends its picture only as HEVC.".into());
        }
        let mut encoder = Self {
            codec: None,
            asked: turning.get(),
            size: turning.get(),
            turning,
            wish: *wish,
            bitrate: wish.bitrate,
            place: Box::new(place),
            still: Still::default(),
            parameters: Vec::new(),
        };
        encoder.open()?;
        Ok(encoder)
    }

    fn close(&mut self) {
        if let Some(codec) = self.codec.take() {
            let _ = codec.stop();
        }
    }

    fn open(&mut self) -> Result<(), Problem> {
        self.close();
        self.asked = self.turning.get();
        self.parameters.clear();
        self.still = Still::default();
        let mut problem = "This device has no encoder for the video.".to_string();
        for size in smaller(self.asked) {
            self.size = size;
            // Some encoders refuse words that they do not know, although they should not.
            for eager in [true, false] {
                let Some(codec) = MediaCodec::from_encoder_type("video/hevc") else {
                    return Err(problem);
                };
                match self.start(&codec, eager) {
                    Ok(surface) => {
                        self.codec = Some(codec);
                        return (self.place)(surface, self.size);
                    }
                    Err(error) => problem = format!("The video encoder did not start: {error}"),
                }
            }
        }
        Err(problem)
    }

    fn start(&self, codec: &MediaCodec, eager: bool) -> ndk::media_error::Result<NativeWindow> {
        let fps = i32::from(self.wish.max_fps.clamp(1, 240));
        let mut format = MediaFormat::new();
        format.set_str("mime", "video/hevc");
        format.set_i32("width", self.size.width as i32);
        format.set_i32("height", self.size.height as i32);
        format.set_i32("color-format", FROM_SURFACE);
        format.set_i32("bitrate", whole(self.bitrate));
        format.set_i32("frame-rate", fps);
        // A day: keyframes come when they are asked for.
        format.set_i32("i-frame-interval", 86_400);
        format.set_i64("repeat-previous-frame-after", REPEAT_US);
        // BT.709, limited range, as from a PC.
        format.set_i32("color-standard", 1);
        format.set_i32("color-range", 2);
        format.set_i32("color-transfer", 3);
        if eager {
            format.set_i32("bitrate-mode", CONSTANT);
            format.set_i32("latency", 1);
            format.set_i32("low-latency", 1);
            format.set_i32("priority", 0);
            format.set_i32("max-bframes", 0);
            format.set_f32("max-fps-to-encoder", fps as f32);
        }
        codec.configure(&format, None, MediaCodecDirection::Encoder)?;
        // Between these two calls, or Android refuses.
        let surface = codec.create_input_surface()?;
        codec.start()?;
        Ok(surface)
    }

    fn picture(&self, buffer: &OutputBuffer) -> Option<EncodedFrame> {
        let bytes = content(buffer);
        if bytes.is_empty() {
            return None;
        }
        let keyframe = buffer.info().flags() & KEYFRAME != 0;
        let mut data = Vec::with_capacity(self.parameters.len() + bytes.len());
        if keyframe && !starts_with_parameters(bytes) {
            data.extend(&self.parameters);
        }
        data.extend(bytes);
        // Android's times are on another clock, so the delay in the encoder is not in these.
        let now = clock::now();
        Some(EncodedFrame {
            data,
            keyframe,
            size: self.size,
            id: 0,
            times: FrameTimes {
                composed: now,
                captured: now,
                encoded: now,
                ..Default::default()
            },
        })
    }
}

impl Drop for PhoneEncoder {
    fn drop(&mut self) {
        self.close();
    }
}

impl Encoder for PhoneEncoder {
    fn next(&mut self, keyframe: bool, wait: Duration) -> Result<Option<EncodedFrame>, Problem> {
        if self.turning.get() != self.asked {
            // Begins with a keyframe by itself.
            self.open()?;
        }
        let picture = self.take(keyframe, wait)?;
        let kind = picture.as_ref().map(|picture| picture.keyframe);
        if self.still.look(keyframe, kind, Instant::now()) {
            self.open()?;
        }
        Ok(picture)
    }

    fn set_bitrate(&mut self, bitrate: u64) {
        self.bitrate = bitrate;
        if let Some(codec) = &self.codec {
            let mut wish = MediaFormat::new();
            wish.set_i32("video-bitrate", whole(bitrate));
            let _ = codec.set_parameters(wish);
        }
    }
}

impl PhoneEncoder {
    fn take(&mut self, keyframe: bool, wait: Duration) -> Result<Option<EncodedFrame>, Problem> {
        let words = |error| format!("The video encoder stopped: {error}");
        let codec = self.codec.as_ref().ok_or("The video encoder is closed.")?;
        if keyframe {
            let mut wish = MediaFormat::new();
            wish.set_i32("request-sync", 0);
            // Not every encoder knows it. Then the next repetition of the wish may help.
            let _ = codec.set_parameters(wish);
        }
        let buffer = match codec.dequeue_output_buffer(wait).map_err(words)? {
            DequeuedOutputBufferInfoResult::Buffer(buffer) => buffer,
            _ => return Ok(None),
        };
        let parameters =
            (buffer.info().flags() & PARAMETERS != 0).then(|| content(&buffer).to_vec());
        let picture = match parameters {
            Some(_) => None,
            None => self.picture(&buffer),
        };
        codec.release_output_buffer(buffer, false).map_err(words)?;
        if let Some(parameters) = parameters {
            self.parameters = parameters;
        }
        Ok(picture)
    }
}

/// The size itself, and what to try when the encoder does not take it. Encoders without hardware
/// may stop at 512.
fn smaller(size: Size) -> impl Iterator<Item = Size> {
    let longest = size.width.max(size.height);
    let steps = [1920, 1280, 512].into_iter().filter(move |&l| l < longest);
    std::iter::once(longest).chain(steps).map(move |l| {
        let side = |side: u32| ((side * l / longest) / ALIGN * ALIGN).max(16);
        Size {
            width: side(size.width),
            height: side(size.height),
        }
    })
}

fn whole(bitrate: u64) -> i32 {
    i32::try_from(bitrate).unwrap_or(i32::MAX)
}

fn content<'a>(buffer: &'a OutputBuffer) -> &'a [u8] {
    let info = buffer.info();
    let start = usize::try_from(info.offset()).unwrap_or(0);
    let len = usize::try_from(info.size()).unwrap_or(0);
    buffer.buffer().get(start..start + len).unwrap_or(&[])
}

/// Whether the first unit behind its start code is a parameter set.
fn starts_with_parameters(data: &[u8]) -> bool {
    let start = data.iter().position(|&b| b != 0).unwrap_or(0) + 1;
    data.get(start)
        .is_some_and(|header| (32..=34).contains(&(header >> 1 & 0x3f)))
}
