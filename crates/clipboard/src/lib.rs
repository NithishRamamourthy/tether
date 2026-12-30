//! Copy on one machine and paste on the other: text, pictures, files and folders.
//!
//! ```text
//! board thread:  Windows' clipboard. Notices copies, and offers what the other side copied
//! link task:     tells the other side about copies, and brings over what is pasted
//! ```
//!
//! Only the kind of content is announced when something is copied, and short text with it. The
//! rest is sent when somebody pastes. Everything runs on the connection of a session, so only a
//! paired device gets here.
//!
//! Android has `plain` instead of the board.

#[cfg(windows)]
mod board;
#[cfg(windows)]
mod bridge;
mod dib;
#[cfg(windows)]
pub mod drops;
mod error;
#[cfg(windows)]
mod files;
#[cfg(not(windows))]
#[path = "no_files.rs"]
mod files;
mod link;
// Only for pasting files.
#[cfg_attr(not(windows), allow(dead_code))]
mod names;
#[cfg(windows)]
mod object;
mod pace;
mod plain;
#[cfg(windows)]
mod read;
#[cfg(windows)]
mod shared;
#[cfg(test)]
#[cfg(windows)]
mod tests;
#[cfg_attr(not(windows), allow(dead_code))]
mod wire;

#[cfg(windows)]
pub use bridge::{Helper, Task};
use error::{Error, Result};
pub use plain::{Content, Plain, start_plain};
#[cfg(windows)]
pub use shared::{Clipboard, start, start_as_helper, start_through};
