//! Capture, encode, decode and present. Frames stay on the GPU throughout. Also the codec for
//! sound.
//!
//! The host runs `Capturer` and `Encoder` on one thread; the viewer runs
//! `Decoder` and `Presenter` on another. Each side owns its own [`Gpu`].

pub mod capture;
pub mod decode;
pub mod encode;
mod error;
mod ff;
pub mod gpu;
pub mod hub;
pub mod opus;
pub mod overlay;
pub mod present;
pub mod process;
pub mod readback;
mod rotate;
mod types;
pub mod window;

pub use error::{MediaError, Result};
pub use gpu::{Display, Gpu};
pub use stream::picture::{Codec, EncodedFrame, FrameTimes, Size};
pub use stream::{clock, handoff};
pub use types::{CapturedFrame, DecodedFrame, Look};
pub use window::Window;
