//! Pairing with a one-time PIN.
//!
//! ```text
//! client -> host   name, SPAKE2 message
//! host -> client   name, SPAKE2 message
//! client -> host   proof
//! host -> client   proof
//! ```
//!
//! SPAKE2 turns the PIN into a strong shared key, and what is sent allows no offline guessing.
//! The proofs also cover both certificates, both names and the TLS session. Someone in the
//! middle has two different TLS sessions, so relaying the messages fails even with the right PIN.
//!
//! The `spake2` crate may not be constant-time. A PIN lives for two minutes and three attempts,
//! which leaves too few samples for a timing attack.

use crate::error::Close;
use crate::identity::clean_name;
use crate::{Device, DeviceId, Error, Result, Store, tls};
use quinn::{Connection, RecvStream, SendStream};
use ring::hkdf::{HKDF_SHA256, Salt};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use spake2::{Ed25519Group, Password, Spake2};
use std::fmt;
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_secs(120);
const ATTEMPTS: u32 = 3;
const CLOSE_LIMIT: Duration = Duration::from_secs(2);
const VERSION: u8 = 1;
const SPAKE_LEN: usize = 33;
const MAX_HELLO: usize = 256;
const PROOF_LEN: usize = 32;

/// Six digits, shown on one device and typed on the other.
#[derive(Clone, PartialEq, Eq)]
pub struct Pin(String);

impl Pin {
    fn random() -> Result<Self> {
        let mut bytes = [0; 4];
        loop {
            SystemRandom::new()
                .fill(&mut bytes)
                .map_err(|_| Error::Crypto("no random numbers".into()))?;
            let number = u32::from_be_bytes(bytes);
            // Reject the uneven end of the range, so that every PIN is equally likely.
            if number < u32::MAX / 1_000_000 * 1_000_000 {
                return Ok(Self(format!("{:06}", number % 1_000_000)));
            }
        }
    }
}

impl fmt::Display for Pin {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Keeps the PIN out of logs.
impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Pin(hidden)")
    }
}

impl FromStr for Pin {
    type Err = Error;

    /// Accepts spaces and dashes, as people type them.
    fn from_str(text: &str) -> Result<Self> {
        let digits: String = text.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
        if digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit()) {
            Ok(Self(digits))
        } else {
            Err(Error::NotAPin)
        }
    }
}

/// The PIN being shown, if any.
#[derive(Default)]
pub(crate) struct Desk(Mutex<State>);

#[derive(Default)]
struct State {
    offer: Option<Offer>,
    offers_made: u64,
}

struct Offer {
    number: u64,
    pin: Pin,
    expires: Instant,
    attempts: u32,
}

/// Permission to try once.
pub(crate) struct Attempt {
    offer: u64,
    pin: Pin,
}

impl Desk {
    /// Shows a new PIN, which replaces the previous one.
    pub fn open(&self, now: Instant) -> Result<Pin> {
        let pin = Pin::random()?;
        let mut state = self.lock();
        state.offers_made += 1;
        state.offer = Some(Offer {
            number: state.offers_made,
            pin: pin.clone(),
            expires: now + LIFETIME,
            attempts: ATTEMPTS,
        });
        Ok(pin)
    }

    pub fn is_open(&self, now: Instant) -> bool {
        let offer = &self.lock().offer;
        offer
            .as_ref()
            .is_some_and(|o| now < o.expires && o.attempts > 0)
    }

    pub fn close(&self) {
        self.lock().offer = None;
    }

    /// Counts the attempt when it starts, so that hanging up early does not give a free guess.
    pub fn attempt(&self, now: Instant) -> Result<Attempt> {
        let mut state = self.lock();
        let offer = state
            .offer
            .as_mut()
            .filter(|o| now < o.expires && o.attempts > 0)
            .ok_or(Error::NotPairing)?;
        offer.attempts -= 1;
        Ok(Attempt {
            offer: offer.number,
            pin: offer.pin.clone(),
        })
    }

    /// Uses the PIN up. Fails if it was used, replaced or expired since the attempt began.
    fn redeem(&self, attempt: &Attempt, now: Instant) -> Result<()> {
        self.lock()
            .offer
            .take_if(|o| o.number == attempt.offer && now < o.expires)
            .map(drop)
            .ok_or(Error::NotPairing)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Hello {
    name: String,
    spake: [u8; SPAKE_LEN],
}

impl Hello {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = vec![VERSION];
        bytes.extend(self.spake);
        bytes.extend(self.name.as_bytes());
        bytes
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let rest = bytes.strip_prefix(&[VERSION]).ok_or(Error::Protocol)?;
        let (spake, name) = rest
            .split_first_chunk::<SPAKE_LEN>()
            .ok_or(Error::Protocol)?;
        let name = std::str::from_utf8(name).map_err(|_| Error::Protocol)?;
        Ok(Self {
            name: clean_name(name),
            spake: *spake,
        })
    }

    async fn send(&self, stream: &mut SendStream) -> Result<()> {
        let bytes = self.encode();
        stream
            .write_all(&(bytes.len() as u16).to_be_bytes())
            .await?;
        Ok(stream.write_all(&bytes).await?)
    }

    async fn receive(stream: &mut RecvStream) -> Result<Self> {
        let mut len = [0; 2];
        stream.read_exact(&mut len).await?;
        let len = usize::from(u16::from_be_bytes(len));
        if len > MAX_HELLO {
            return Err(Error::Protocol);
        }
        let mut bytes = vec![0; len];
        stream.read_exact(&mut bytes).await?;
        Self::parse(&bytes)
    }
}

/// The two devices, in the same order on both sides.
struct Parties<'a> {
    client: (DeviceId, &'a str),
    host: (DeviceId, &'a str),
}

struct Proofs {
    client: hmac::Key,
    host: hmac::Key,
    covered: Vec<u8>,
}

impl Proofs {
    fn new(shared: &[u8], tls_session: &[u8; 32], parties: &Parties) -> Result<Self> {
        let secret = Salt::new(HKDF_SHA256, tls_session).extract(shared);
        let key = |role: &[u8]| {
            secret
                .expand(&[b"tether pairing ", role], hmac::HMAC_SHA256)
                .map(hmac::Key::from)
                .map_err(|_| Error::Crypto("key derivation".into()))
        };
        let mut covered = Vec::new();
        for (id, name) in [parties.client, parties.host] {
            covered.extend(id.as_bytes());
            covered.extend((name.len() as u32).to_be_bytes());
            covered.extend(name.as_bytes());
        }
        Ok(Self {
            client: key(b"client")?,
            host: key(b"host")?,
            covered,
        })
    }

    async fn send(&self, key: &hmac::Key, stream: &mut SendStream) -> Result<()> {
        let proof = hmac::sign(key, &self.covered);
        Ok(stream.write_all(proof.as_ref()).await?)
    }

    async fn check(&self, key: &hmac::Key, stream: &mut RecvStream) -> Result<()> {
        let mut proof = [0; PROOF_LEN];
        stream.read_exact(&mut proof).await?;
        hmac::verify(key, &self.covered, &proof).map_err(|_| Error::WrongPin)
    }
}

/// A value only the two ends of this TLS session know.
fn tls_session(connection: &Connection) -> Result<[u8; 32]> {
    let mut value = [0; 32];
    connection
        .export_keying_material(&mut value, b"tether pairing", b"")
        .map_err(|_| Error::Crypto("no TLS exporter".into()))?;
    Ok(value)
}

type Spake = Spake2<Ed25519Group>;

fn spake_message(message: Vec<u8>) -> Result<[u8; SPAKE_LEN]> {
    message.try_into().map_err(|_| Error::Protocol)
}

fn identity(id: DeviceId) -> spake2::Identity {
    spake2::Identity::new(id.as_bytes())
}

/// The side that types the PIN.
pub(crate) async fn join(
    connection: &Connection,
    own: DeviceId,
    own_name: &str,
    pin: &Pin,
    store: &Store,
) -> Result<Device> {
    let peer = tls::peer_id(connection)?;
    let own_name = clean_name(own_name);
    let (mut send, mut receive) = connection.open_bi().await?;
    let (spake, message) = Spake::start_a(
        &Password::new(pin.0.as_bytes()),
        &identity(own),
        &identity(peer),
    );
    let hello = Hello {
        name: own_name.clone(),
        spake: spake_message(message)?,
    };
    hello.send(&mut send).await?;

    let answer = Hello::receive(&mut receive).await?;
    let shared = spake.finish(&answer.spake).map_err(|_| Error::Protocol)?;
    let parties = Parties {
        client: (own, &own_name),
        host: (peer, &answer.name),
    };
    let proofs = Proofs::new(&shared, &tls_session(connection)?, &parties)?;
    proofs.send(&proofs.client, &mut send).await?;
    proofs.check(&proofs.host, &mut receive).await?;

    let device = Device {
        id: peer,
        name: answer.name,
    };
    store.add(device.clone())?;
    Close::Done.close(connection);
    Ok(device)
}

/// The side that shows the PIN.
pub(crate) async fn host(
    connection: &Connection,
    (mut send, mut receive): (SendStream, RecvStream),
    own: DeviceId,
    own_name: &str,
    desk: &Desk,
    store: &Store,
) -> Result<Device> {
    let peer = tls::peer_id(connection)?;
    let own_name = clean_name(own_name);
    let hello = Hello::receive(&mut receive).await?;
    let attempt = desk.attempt(Instant::now())?;

    let (spake, message) = Spake::start_b(
        &Password::new(attempt.pin.0.as_bytes()),
        &identity(peer),
        &identity(own),
    );
    let answer = Hello {
        name: own_name.clone(),
        spake: spake_message(message)?,
    };
    let shared = spake.finish(&hello.spake).map_err(|_| Error::Protocol)?;
    answer.send(&mut send).await?;

    let parties = Parties {
        client: (peer, &hello.name),
        host: (own, &own_name),
    };
    let proofs = Proofs::new(&shared, &tls_session(connection)?, &parties)?;
    // The other side goes first, so a wrong guess learns nothing but that it was wrong.
    proofs.check(&proofs.client, &mut receive).await?;
    desk.redeem(&attempt, Instant::now())?;
    let device = Device {
        id: peer,
        name: hello.name,
    };
    store.add(device.clone())?;
    proofs.send(&proofs.host, &mut send).await?;
    // The other side closes once it has our proof. Closing first could discard it. The pairing
    // is already done, so if that takes too long it does not matter.
    let _ = tokio::time::timeout(CLOSE_LIMIT, connection.closed()).await;
    Ok(device)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn pins_are_six_digits_and_differ() {
        let pins: Vec<Pin> = (0..50).map(|_| Pin::random().unwrap()).collect();
        assert!(
            pins.iter()
                .all(|p| p.to_string().parse::<Pin>().unwrap() == *p)
        );
        assert!(pins.iter().any(|p| *p != pins[0]));
        assert_eq!("012-345".parse::<Pin>().unwrap().to_string(), "012345");
        assert_eq!(format!("{:?}", pins[0]), "Pin(hidden)");
        for bad in ["", "12345", "1234567", "12345a", "१२३४५६"] {
            assert!(bad.parse::<Pin>().is_err(), "{bad}");
        }
    }

    #[test]
    fn no_pin_no_attempt() {
        let desk = Desk::default();
        assert!(matches!(
            desk.attempt(Instant::now()),
            Err(Error::NotPairing)
        ));
        desk.open(Instant::now()).unwrap();
        desk.close();
        assert!(desk.attempt(Instant::now()).is_err());
    }

    #[test]
    fn attempts_run_out() {
        let (desk, now) = (Desk::default(), Instant::now());
        desk.open(now).unwrap();
        for _ in 0..ATTEMPTS {
            assert!(desk.is_open(now));
            assert!(desk.attempt(now).is_ok());
        }
        assert!(!desk.is_open(now));
        assert!(matches!(desk.attempt(now), Err(Error::NotPairing)));
    }

    #[test]
    fn a_pin_works_once_even_with_two_attempts_in_flight() {
        let (desk, now) = (Desk::default(), Instant::now());
        desk.open(now).unwrap();
        let (first, second) = (desk.attempt(now).unwrap(), desk.attempt(now).unwrap());
        assert!(desk.redeem(&first, now).is_ok());
        assert!(desk.redeem(&second, now).is_err());
        assert!(desk.attempt(now).is_err());
    }

    #[test]
    fn pins_expire_and_are_replaced() {
        let (desk, now) = (Desk::default(), Instant::now());
        desk.open(now).unwrap();
        let attempt = desk.attempt(now).unwrap();
        assert!(desk.attempt(now + LIFETIME).is_err());
        assert!(desk.redeem(&attempt, now + LIFETIME).is_err());
        desk.open(now).unwrap();
        assert!(
            desk.redeem(&attempt, now).is_err(),
            "belongs to the old PIN"
        );
    }

    proptest! {
        #[test]
        fn hello_survives_any_bytes(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let _ = Hello::parse(&bytes);
        }

        #[test]
        fn hello_round_trip(name in "[a-zA-Z0-9é]{1,40}", spake in prop::array::uniform32(any::<u8>())) {
            let mut message = [0x41; SPAKE_LEN];
            message[1..].copy_from_slice(&spake);
            let hello = Hello { name, spake: message };
            prop_assert_eq!(Hello::parse(&hello.encode()).unwrap(), hello);
        }

        /// The exchange itself must survive hostile messages too.
        #[test]
        fn spake_survives_any_message(bytes in prop::collection::vec(any::<u8>(), 0..40), side in 0u8..3) {
            let mut bytes = bytes;
            if let Some(first) = bytes.first_mut() { *first = [b'A', b'B', *first][side as usize]; }
            let id = spake2::Identity::new(b"x");
            let (state, _) = Spake::start_b(&Password::new(b"123456"), &id, &id);
            let _ = state.finish(&bytes);
        }
    }
}
