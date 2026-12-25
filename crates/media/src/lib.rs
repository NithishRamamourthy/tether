//! Capture, encode, decode and present. Frames stay on the GPU throughout.
//!
//! The host runs `Capturer` and `Encoder` on one thread; the viewer runs
//! `Decoder` and `Presenter` on another. Each side owns its own [`Gpu`].

pub mod capture;
pub mod clock;
pub mod decode;
pub mod encode;
mod error;
mod ff;
pub mod gpu;
pub mod handoff;
pub mod present;
pub mod process;
mod types;

pub use error::{MediaError, Result};
pub use gpu::{Display, Gpu};
pub use types::{CapturedFrame, Codec, DecodedFrame, EncodedFrame, FrameTimes, Size};
