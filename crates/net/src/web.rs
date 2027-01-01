//! The certificate with which this device answers web browsers.

use crate::{DeviceId, Result, Store, tls};
use std::sync::Arc;

/// HTTPS with the identity in `store`, which should be one of its own: browsers have no identity
/// that we could know them by, so what they may do is decided later. Also returns the hash of the
/// certificate, which browsers show as its SHA-256 fingerprint.
pub fn server(store: &Store) -> Result<(Arc<rustls::ServerConfig>, DeviceId)> {
    let identity = store.identity()?;
    Ok((Arc::new(tls::web(&identity)?), identity.id()))
}
