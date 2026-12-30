//! The part of the Android app that is written in Rust: everything but the interface.
//!
//! ```text
//! Kotlin threads:  touch, keys, pads -> host
//! receive thread:  UDP -> frames in order -> Handoff
//! report thread:   loss, delay and input -> host
//! feed thread:     Handoff -> MediaCodec
//! show thread:     MediaCodec -> Surface
//! sound callback:  buffered sound -> output device
//! ```

#![cfg(target_os = "android")]

mod app;
mod bridge;
mod encoder;
mod others;
mod panel;
mod play;
mod shown;
mod sound;
mod video;

use std::sync::{Mutex, MutexGuard, PoisonError};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
