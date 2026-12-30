//! The media wire format. No I/O: bytes in, bytes out.
//!
//! ```text
//! datagram = header | AES-256-GCM(payload) | tag          (packet)
//! payload  = shard header | shard                         (fec, for video)
//!          | message                                      (wire, for everything else)
//! ```
//!
//! Everything that parses network bytes returns an error on bad input and never panics.

#![forbid(unsafe_code)]

mod error;
pub mod fec;
pub mod mouse;
pub mod packet;
pub mod wire;

pub use error::{ProtoError, Result};
