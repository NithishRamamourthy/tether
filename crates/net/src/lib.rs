//! Finding, pairing and connecting devices.
//!
//! A device is its TLS key: [`DeviceId`] is the hash of a self-signed certificate made on first
//! run. [`Node::pair`] makes two devices trust each other, proven by a one-time PIN shown on one
//! and typed on the other. After that [`Node::connect`] accepts only that exact certificate.

mod cable;
pub mod control;
pub mod discovery;
mod error;
mod identity;
pub mod local;
pub mod media;
mod node;
mod pairing;
pub mod store;
pub mod ticket;
mod tls;
mod wake;
pub mod web;

pub use error::{Error, Result};
pub use identity::{Device, DeviceId};
pub use node::{Event, Mouse, Node, PORT, Panel, Session};
pub use pairing::Pin;
pub use quinn::{Connection, ConnectionError};
// For protocols with streams of their own on a session's connection.
pub use quinn::{ReadError, ReadExactError, RecvStream, SendStream, WriteError};
pub use store::Store;
pub use wake::{Sleeper, own_addresses};
