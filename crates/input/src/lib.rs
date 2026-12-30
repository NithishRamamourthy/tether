//! Keyboard, mouse and gamepads, from the viewer's hands to the host's programs.
//!
//! Nothing here logs or stores what is typed.

pub mod cursor;
pub mod gamepad;
pub mod inject;
pub mod keys;
mod touch;

pub use gamepad::Pads;
pub use inject::Injector;
pub use stream::order::{self, Inbox, Outbox};

/// Marks the input that we create, so that a viewer on the same machine does not send it back.
pub const TAG: usize = 0x7E74_E12D;
