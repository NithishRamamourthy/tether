//! Sound, from the host's output device to the viewer's.
//!
//! ```text
//! host:    capture -> slices of 5 ms -> Opus -> network
//! viewer:  network -> Opus -> Jitter -> playback
//! ```

pub mod capture;
pub mod check;
mod device;
pub mod jitter;
pub mod meters;
pub mod playback;
mod programs;
mod sound;
pub mod speaker;

pub use sound::Sound;

/// One moment of stereo sound, left and right.
pub type Sample = [f32; 2];
