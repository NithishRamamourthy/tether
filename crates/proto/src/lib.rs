//! The media wire format. No I/O: bytes in, bytes out.
//!
//! ```text
//! datagram = header | AES-256-GCM(payload) | tag          (packet)
//! payload  = shard header | shard                         (fec, for video)
//! ```
//!
//! Everything that parses network bytes returns an error on bad input and never panics.

#![forbid(unsafe_code)]

mod error;
pub mod fec;
pub mod packet;

pub use error::{ProtoError, Result};
