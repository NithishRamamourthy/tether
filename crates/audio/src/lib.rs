//! Sound, from the host's output device to the viewer's.
//!
//! ```text
//! host:    capture -> slices of 5 ms -> Opus -> network
//! viewer:  network -> Opus -> Jitter -> playback
//! ```

pub mod capture;
pub mod check;
mod device;
pub mod listen;
pub mod meters;
pub mod microphone;
pub mod playback;
mod programs;
pub mod speaker;

pub use stream::Sample;
pub use stream::sound::Sound;

/// The viewer's side, with FFmpeg's decoder.
pub fn sound() -> media::Result<Sound> {
    let mut decoder = media::opus::Decoder::new()?;
    Ok(Sound::new(Box::new(move |packet| {
        decoder.decode(packet).ok()
    })))
}
