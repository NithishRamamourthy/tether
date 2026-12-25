//! The panel on a phone: what it shows of this PC, and what it may do here.
//!
//! This runs as a process of its own for each phone, always with the rights of the user who is
//! signed in. Whoever holds the connection, possibly the service with all rights, only passes
//! bytes on. So a phone can never reach more than the user could.

pub mod config;
pub mod message;

#[cfg(windows)]
mod actions;
#[cfg(windows)]
mod ai;
#[cfg(windows)]
pub mod discord;
#[cfg(windows)]
mod games;
#[cfg(windows)]
mod media;
#[cfg(windows)]
mod source;
#[cfg(windows)]
mod stats;
#[cfg(windows)]
mod volume;

#[cfg(windows)]
pub use actions::parse_keys;
#[cfg(windows)]
pub use source::run;
