//! The parts of a stream that are the same on every system: putting packets back in order,
//! relating two clocks, sending input reliably and buffering sound.
//!
//! The viewers for Windows and for Android are built around this. The hosts too: [`outgoing`],
//! [`rate`], [`pacing`] and [`send`] serve both, and [`serve`] is a whole host for a device that has
//! no desktop, like a phone. [`guest`] lets the mouse of another device work on one.

pub mod assembler;
pub mod clock;
pub mod guest;
pub mod handoff;
pub mod hands;
pub mod jitter;
pub mod keep_up;
pub mod link;
pub mod order;
pub mod outgoing;
pub mod pacing;
pub mod phase;
pub mod picture;
pub mod rate;
pub mod send;
pub mod serve;
pub mod simulate;
pub mod sound;
pub mod source;
pub mod still;
pub mod sync;
pub mod typing;

pub use link::{Link, Sink};
pub use simulate::Simulation;

/// One moment of stereo sound, left and right.
pub type Sample = [f32; 2];
pub const SAMPLE_RATE: u32 = 48_000;
/// Moments per slice of sound: 5 ms.
pub const SLICE_FRAMES: usize = 240;

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
