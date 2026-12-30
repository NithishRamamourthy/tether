//! Plays the host's sound through AAudio, with as little delay as the device allows, and sends the
//! microphone the other way.

use crate::lock;
use crate::play::Shared;
use ndk::audio::{
    AudioCallbackResult, AudioDirection, AudioError, AudioFormat, AudioInputPreset,
    AudioPerformanceMode, AudioSharingMode, AudioStream, AudioStreamBuilder, AudioUsage,
};
use proto::wire::AudioPacket;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use stream::clock;
use stream::outgoing::SoundPackets;
use stream::sound::{Decode, Sound};
use stream::{SAMPLE_RATE, SLICE_FRAMES, Sample};

/// Opus allows no longer packet than 120 ms, but the host never sends more than a slice.
const MAX_FRAMES: usize = SLICE_FRAMES * 4;
const POLL: Duration = Duration::from_millis(100);

struct Opus(NonNull<opusic_sys::OpusDecoder>);

// SAFETY: a decoder has no ties to the thread that made it, and `&mut` keeps others out.
unsafe impl Send for Opus {}

impl Opus {
    fn new() -> Option<Self> {
        let mut error = 0;
        // SAFETY: a valid rate and channel count. The pointer is a valid local.
        let decoder = unsafe { opusic_sys::opus_decoder_create(SAMPLE_RATE as i32, 2, &mut error) };
        NonNull::new(decoder).map(Self)
    }

    fn decode(&mut self, packet: &[u8]) -> Option<Vec<f32>> {
        let mut out = vec![0.0; MAX_FRAMES * 2];
        // SAFETY: the decoder is live, the packet has the stated length, and there is room for
        // the stated number of frames of two samples.
        let frames = unsafe {
            opusic_sys::opus_decode_float(
                self.0.as_ptr(),
                packet.as_ptr(),
                packet.len() as i32,
                out.as_mut_ptr(),
                MAX_FRAMES as i32,
                0,
            )
        };
        out.truncate(usize::try_from(frames).ok()? * 2);
        Some(out)
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: ours, and not used again.
        unsafe { opusic_sys::opus_decoder_destroy(self.0.as_ptr()) };
    }
}

pub fn new() -> Option<Sound> {
    let mut opus = Opus::new()?;
    let decode: Decode = Box::new(move |packet| {
        // Without data, Opus would invent something for a lost packet.
        (!packet.is_empty()).then(|| opus.decode(packet)).flatten()
    });
    Some(Sound::new(decode))
}

/// Plays until the session ends. When headphones come or go, it starts anew on what is there.
pub fn run(shared: &Arc<Shared>) {
    while !shared.stopping() {
        let gone = Arc::new(AtomicBool::new(false));
        let playing = open(shared.clone(), gone.clone()).and_then(|stream| {
            stream.request_start()?;
            Ok(stream)
        });
        while playing.is_ok() && !gone.load(Relaxed) && !shared.stopping() {
            std::thread::sleep(POLL);
        }
        drop(playing);
        std::thread::sleep(POLL);
    }
}

fn open(shared: Arc<Shared>, gone: Arc<AtomicBool>) -> Result<AudioStream, AudioError> {
    let stream = AudioStreamBuilder::new()?
        .direction(AudioDirection::Output)
        .sharing_mode(AudioSharingMode::Exclusive)
        .performance_mode(AudioPerformanceMode::LowLatency)
        .usage(AudioUsage::Game)
        .format(AudioFormat::PCM_Float)
        .sample_rate(SAMPLE_RATE as i32)
        .channel_count(2)
        .data_callback(Box::new(move |_, data, frames| {
            // SAFETY: AAudio gives room for this many frames in the format that we asked for,
            // which is two 32-bit floats each. Nobody else has it during the callback.
            let out =
                unsafe { std::slice::from_raw_parts_mut(data.cast::<Sample>(), frames as usize) };
            match &shared.sound {
                Some(sound) => lock(sound).pull(out),
                None => out.fill([0.0; 2]),
            }
            AudioCallbackResult::Continue
        }))
        .error_callback(Box::new(move |_, _| gone.store(true, Relaxed)))
        .open_stream()?;
    // Two bursts are the least that plays without gaps on most devices.
    let _ = stream.set_buffer_size_in_frames(stream.frames_per_burst() * 2);
    Ok(stream)
}

/// Compresses the microphone, or what this device plays.
pub struct Voice(NonNull<opusic_sys::OpusEncoder>);

// SAFETY: an encoder has no ties to the thread that made it, and `&mut` keeps others out.
unsafe impl Send for Voice {}

impl Voice {
    /// `use_` is one of `OPUS_APPLICATION_…`.
    pub fn new(use_: i32) -> Option<Self> {
        let mut error = 0;
        // SAFETY: a valid rate, channel count and use. The pointer is a valid local.
        let encoder =
            unsafe { opusic_sys::opus_encoder_create(SAMPLE_RATE as i32, 2, use_, &mut error) };
        NonNull::new(encoder).map(Self)
    }

    pub fn encode(&mut self, slice: &[Sample]) -> Option<Vec<u8>> {
        let mut out = vec![0; AudioPacket::MAX_SLICE];
        // SAFETY: the encoder is live, the slice has the stated number of frames of two samples,
        // and there is room for the stated number of bytes.
        let len = unsafe {
            opusic_sys::opus_encode_float(
                self.0.as_ptr(),
                slice.as_ptr().cast(),
                slice.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        out.truncate(usize::try_from(len).ok()?);
        Some(out)
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        // SAFETY: ours, and not used again.
        unsafe { opusic_sys::opus_encoder_destroy(self.0.as_ptr()) };
    }
}

/// Sends the microphone while the user wants that, until the session ends.
pub fn speak(shared: &Arc<Shared>) {
    while !shared.stopping() {
        if shared.speaks() {
            let gone = Arc::new(AtomicBool::new(false));
            let hearing = listen(shared.clone(), gone.clone()).and_then(|stream| {
                stream.request_start()?;
                Ok(stream)
            });
            while hearing.is_ok() && shared.speaks() && !gone.load(Relaxed) && !shared.stopping() {
                std::thread::sleep(POLL);
            }
        }
        std::thread::sleep(POLL);
    }
}

fn listen(shared: Arc<Shared>, gone: Arc<AtomicBool>) -> Result<AudioStream, AudioError> {
    let mut voice = Voice::new(opusic_sys::OPUS_APPLICATION_VOIP);
    let mut packets = SoundPackets::default();
    let mut waiting: Vec<Sample> = Vec::new();
    AudioStreamBuilder::new()?
        .direction(AudioDirection::Input)
        .sharing_mode(AudioSharingMode::Shared)
        .performance_mode(AudioPerformanceMode::LowLatency)
        // Android then keeps what the phone plays out of it.
        .input_preset(AudioInputPreset::VoiceCommunication)
        .format(AudioFormat::PCM_Float)
        .sample_rate(SAMPLE_RATE as i32)
        .channel_count(1)
        .data_callback(Box::new(move |_, data, frames| {
            // SAFETY: AAudio gives this many frames in the format that we asked for, which is one
            // 32-bit float each.
            let heard = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), frames as usize) };
            waiting.extend(heard.iter().map(|&sample| [sample; 2]));
            let (slices, rest) = waiting.as_chunks::<SLICE_FRAMES>();
            for slice in slices {
                if let (Some(voice), Some(link)) = (&mut voice, shared.link())
                    && let Some(current) = voice.encode(slice)
                {
                    link.speak(&mut packets, current, clock::now());
                }
            }
            waiting = rest.to_vec();
            AudioCallbackResult::Continue
        }))
        .error_callback(Box::new(move |_, _| gone.store(true, Relaxed)))
        .open_stream()
}
