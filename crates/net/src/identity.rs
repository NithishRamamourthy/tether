use crate::{Error, Result};
use ring::digest::{SHA256, digest};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::fmt;
use std::str::FromStr;

/// The SHA-256 hash of a device's certificate. This, never the name, is what gets trusted.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId([u8; 32]);

impl DeviceId {
    pub(crate) fn of(certificate: &CertificateDer) -> Self {
        let mut id = [0; 32];
        id.copy_from_slice(digest(&SHA256, certificate).as_ref());
        Self(id)
    }

    pub(crate) fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl FromStr for DeviceId {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let text = text.as_bytes();
        if text.len() != 64 {
            return Err(Error::Protocol);
        }
        let mut id = [0; 32];
        for (byte, pair) in id.iter_mut().zip(text.chunks(2)) {
            let digit = |c: u8| (c as char).to_digit(16).ok_or(Error::Protocol);
            *byte = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
        }
        Ok(Self(id))
    }
}

/// Another computer running this app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    /// Chosen by that device, for display only.
    pub name: String,
}

const MAX_NAME: usize = 40;

/// Makes a name from the network safe to show: no control or text-direction characters that
/// could disguise it, and a bounded length.
pub(crate) fn clean_name(name: &str) -> String {
    let invisible = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let clean: String = name
        .chars()
        .filter(|&c| !invisible(c))
        .take(MAX_NAME)
        .collect();
    match clean.trim() {
        "" => "Unnamed device".into(),
        name => name.into(),
    }
}

/// This device's certificate and private key.
pub(crate) struct Identity {
    pub certificate: CertificateDer<'static>,
    pub key: PrivatePkcs8KeyDer<'static>,
}

impl Identity {
    pub fn generate() -> Result<Self> {
        let failed = |e: rcgen::Error| Error::Crypto(e.to_string());
        // The other side checks the hash, so the certificate says nothing about its owner.
        let made = rcgen::generate_simple_self_signed(["tether".to_string()]).map_err(failed)?;
        Ok(Self {
            certificate: made.cert.der().clone(),
            key: PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()),
        })
    }

    pub fn id(&self) -> DeviceId {
        DeviceId::of(&self.certificate)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = (self.certificate.len() as u32).to_be_bytes().to_vec();
        bytes.extend(self.certificate.iter());
        bytes.extend(self.key.secret_pkcs8_der());
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (len, rest) = bytes.split_first_chunk::<4>()?;
        let (certificate, key) = rest.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        if certificate.is_empty() || key.is_empty() {
            return None;
        }
        Some(Self {
            certificate: certificate.to_vec().into(),
            key: key.to_vec().into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_survive_text() {
        let id = Identity::generate().unwrap().id();
        assert_eq!(id.to_string().parse::<DeviceId>().unwrap(), id);
        for bad in ["", "zz", &"g".repeat(64), &"é".repeat(32)] {
            assert!(bad.parse::<DeviceId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn identities_are_unique_and_survive_storage() {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        assert_ne!(a.id(), b.id());
        let restored = Identity::from_bytes(&a.to_bytes()).unwrap();
        assert_eq!(restored.id(), a.id());
        assert_eq!(restored.key, a.key);
        for bad in [&b""[..], &[0; 4], &[255; 9]] {
            assert!(Identity::from_bytes(bad).is_none());
        }
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(clean_name("  Living room PC "), "Living room PC");
        assert_eq!(clean_name("a\r\nb\u{202e}c\u{200b}"), "abc");
        assert_eq!(clean_name("\n\t "), "Unnamed device");
        assert_eq!(clean_name(&"é".repeat(500)).chars().count(), MAX_NAME);
    }
}
