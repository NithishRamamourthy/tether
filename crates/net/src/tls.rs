//! TLS 1.3 with self-signed certificates on both sides.
//!
//! The handshake proves that the peer holds the key of the certificate it shows. Whether that
//! certificate is trusted is decided by its [`DeviceId`]: in the handshake when connecting to a
//! known device, and straight after it when accepting.

use crate::identity::Identity;
use crate::{DeviceId, Error, Result};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, PeerIncompatible, SignatureScheme};
use std::sync::Arc;
use std::time::Duration;

/// Protocols are kept apart by ALPN, so a pairing connection can never become a session.
pub const SESSION: &[u8] = b"tether-session/5";
/// Before 0.4.7, where a [`proto::wire::Control`] that is not known ends the session. Each side still
/// accepts the older ones.
pub const SESSION_WITHOUT_MORE: &[u8] = b"tether-session/4";
/// The same without [`proto::wire::InputEvent::Text`].
pub const SESSION_WITHOUT_TEXT: &[u8] = b"tether-session/3";
pub const PAIRING: &[u8] = b"tether-pairing/1";
/// Two paired devices that tell each other how to wake them.
pub const GREETING: &[u8] = b"tether-greeting/1";
/// A paired device far away asks us to wake one that is on our network.
pub const WAKING: &[u8] = b"tether-waking/1";
/// A paired phone shows this device's panel. It is no session, so it disturbs none.
pub const PANEL: &[u8] = b"tether-panel/1";

/// Two paired computers that share a mouse and a keyboard. It is no session either.
pub const MOUSE: &[u8] = b"tether-mouse/1";
/// Someone who has scanned this device's QR code hands over the offer of another one.
pub const HANDING: &[u8] = b"tether-handing/1";
/// Only between programs on one machine, see [`crate::local`].
pub const LOCAL: &[u8] = b"tether-local/1";

/// What a [`crate::Node`] answers to.
pub const ALL: &[&[u8]] = &[
    SESSION,
    SESSION_WITHOUT_MORE,
    SESSION_WITHOUT_TEXT,
    PAIRING,
    GREETING,
    WAKING,
    PANEL,
    MOUSE,
    HANDING,
];

#[derive(Debug)]
struct Verifier {
    provider: Arc<CryptoProvider>,
    /// The only acceptable server, if known.
    expected: Option<DeviceId>,
}

impl Verifier {
    fn signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn no_tls12() -> rustls::Error {
    PeerIncompatible::Tls12NotOffered.into()
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer,
        _: &[CertificateDer],
        _: &ServerName,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        match self.expected {
            Some(id) if id != DeviceId::of(certificate) => {
                Err(rustls::CertificateError::ApplicationVerificationFailure.into())
            }
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Verifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    /// Accepts any certificate, since unpaired devices must be able to pair. `node` checks the
    /// id before anything else happens on the connection.
    fn verify_client_cert(
        &self,
        _: &CertificateDer,
        _: &[CertificateDer],
        _: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Crypto(error.to_string())
}

fn transport() -> Result<Arc<quinn::TransportConfig>> {
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(Duration::from_secs(10).try_into().map_err(failed)?))
        .keep_alive_interval(Some(Duration::from_secs(3)));
    Ok(Arc::new(transport))
}

pub fn server(identity: &Identity, protocols: &[&[u8]]) -> Result<quinn::ServerConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = Arc::new(Verifier {
        provider: provider.clone(),
        expected: None,
    });
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(failed)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![identity.certificate.clone()],
            identity.key.clone_key().into(),
        )
        .map_err(failed)?;
    tls.alpn_protocols = protocols.iter().map(|p| p.to_vec()).collect();
    let tls = QuicServerConfig::try_from(tls).map_err(failed)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(tls));
    config.transport_config(transport()?);
    Ok(config)
}

/// For browsers, which show no certificate.
pub fn web(identity: &Identity) -> Result<rustls::ServerConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(failed)?
        .with_no_client_auth()
        .with_single_cert(
            vec![identity.certificate.clone()],
            identity.key.clone_key().into(),
        )
        .map_err(failed)?;
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tls)
}

pub fn client(
    identity: &Identity,
    protocols: &[&[u8]],
    expected: Option<DeviceId>,
) -> Result<quinn::ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = Arc::new(Verifier {
        provider: provider.clone(),
        expected,
    });
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(failed)?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(
            vec![identity.certificate.clone()],
            identity.key.clone_key().into(),
        )
        .map_err(failed)?;
    tls.alpn_protocols = protocols.iter().map(|p| p.to_vec()).collect();
    let tls = QuicClientConfig::try_from(tls).map_err(failed)?;
    let mut config = quinn::ClientConfig::new(Arc::new(tls));
    config.transport_config(transport()?);
    Ok(config)
}

/// Who is on the other end. The handshake proved it holds this certificate's key.
pub fn peer_id(connection: &quinn::Connection) -> Result<DeviceId> {
    let certificates = connection
        .peer_identity()
        .and_then(|any| any.downcast::<Vec<CertificateDer<'static>>>().ok())
        .ok_or(Error::Protocol)?;
    certificates
        .first()
        .map(DeviceId::of)
        .ok_or(Error::Protocol)
}

pub fn protocol(connection: &quinn::Connection) -> Option<Vec<u8>> {
    connection
        .handshake_data()?
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .ok()?
        .protocol
}
