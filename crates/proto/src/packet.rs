//! Encrypted datagrams with replay protection.
//!
//! Header: version (1), kind (1), sequence number (8, big endian). It is sent in the clear and
//! authenticated. Each direction has its own secret and one sequence shared by all kinds, so a
//! nonce is never reused.

use crate::{ProtoError, Result};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{self, HKDF_SHA256, Prk};

pub const VERSION: u8 = 1;
/// Fits the 1280-byte MTU of a Tailscale tunnel after IPv6 and UDP headers.
pub const MAX_DATAGRAM: usize = 1200;
pub const HEADER_LEN: usize = 10;
pub const TAG_LEN: usize = 16;
pub const MAX_PAYLOAD: usize = MAX_DATAGRAM - HEADER_LEN - TAG_LEN;

/// A new key is derived after this many packets, far below AES-GCM's safe limit of about 2^28
/// packets of this size (RFC 9001, appendix B.1). Both sides know the key from the sequence
/// number alone.
const PACKETS_PER_KEY: u64 = 1 << 24;

/// How far a packet may arrive behind the newest one.
pub const REPLAY_WINDOW: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Video = 1,
    Audio = 2,
    Input = 3,
    /// Viewer to host: how the stream arrives.
    Report = 4,
    /// Host to viewer: the answer.
    Status = 5,
    /// Viewer to host: capture a little later or earlier. Unknown before 0.4.3, and ignored there.
    Shift = 6,
    /// Viewer to host: send no more pictures a second than this. Unknown before 0.4.6, and ignored
    /// there.
    Limit = 7,
}

impl Kind {
    fn from_byte(byte: u8) -> Result<Self> {
        match byte {
            1 => Ok(Self::Video),
            2 => Ok(Self::Audio),
            3 => Ok(Self::Input),
            4 => Ok(Self::Report),
            5 => Ok(Self::Status),
            6 => Ok(Self::Shift),
            7 => Ok(Self::Limit),
            _ => Err(ProtoError::Malformed),
        }
    }
}

/// The shared secret for one direction of one session.
pub struct Secret(Prk);

impl Secret {
    pub fn new(bytes: &[u8; 32]) -> Self {
        Self(Prk::new_less_safe(HKDF_SHA256, bytes))
    }

    fn key(&self, epoch: u64) -> Result<EpochKey> {
        let epoch_bytes = epoch.to_be_bytes();
        let info = [b"tether packet key".as_slice(), &epoch_bytes];
        let key = self
            .0
            .expand(&info, &AES_256_GCM)
            .map(|okm| LessSafeKey::new(UnboundKey::from(okm)))
            .map_err(|_| ProtoError::Authentication)?;
        let mut iv = [0; NONCE_LEN];
        let info = [b"tether packet iv".as_slice(), &epoch_bytes];
        self.0
            .expand(&info, IvLen)
            .and_then(|okm| okm.fill(&mut iv))
            .map_err(|_| ProtoError::Authentication)?;
        Ok(EpochKey { epoch, key, iv })
    }
}

struct IvLen;

impl hkdf::KeyType for IvLen {
    fn len(&self) -> usize {
        NONCE_LEN
    }
}

struct EpochKey {
    epoch: u64,
    key: LessSafeKey,
    iv: [u8; NONCE_LEN],
}

impl EpochKey {
    fn nonce(&self, sequence: u64) -> Nonce {
        let mut nonce = self.iv;
        for (byte, s) in nonce[NONCE_LEN - 8..]
            .iter_mut()
            .zip(sequence.to_be_bytes())
        {
            *byte ^= s;
        }
        Nonce::assume_unique_for_key(nonce)
    }
}

/// Encrypts outgoing packets.
pub struct Sealer {
    secret: Secret,
    key: EpochKey,
    next: u64,
}

impl Sealer {
    pub fn new(secret: Secret) -> Result<Self> {
        Self::starting_at(secret, 0)
    }

    fn starting_at(secret: Secret, next: u64) -> Result<Self> {
        let key = secret.key(next / PACKETS_PER_KEY)?;
        Ok(Self { secret, key, next })
    }

    /// Replaces the contents of `datagram` with the sealed packet.
    pub fn seal(&mut self, kind: Kind, payload: &[u8], datagram: &mut Vec<u8>) -> Result<()> {
        if payload.len() > MAX_PAYLOAD {
            return Err(ProtoError::Size);
        }
        let sequence = self.next;
        let epoch = sequence / PACKETS_PER_KEY;
        if epoch != self.key.epoch {
            self.key = self.secret.key(epoch)?;
        }
        // Spend the number before using it, so that no error path can use a nonce twice.
        self.next += 1;

        datagram.clear();
        datagram.extend([VERSION, kind as u8]);
        datagram.extend(sequence.to_be_bytes());
        datagram.extend(payload);
        let (header, body) = datagram.split_at_mut(HEADER_LEN);
        let tag = self
            .key
            .key
            .seal_in_place_separate_tag(self.key.nonce(sequence), Aad::from(&*header), body)
            .map_err(|_| ProtoError::Size)?;
        datagram.extend(tag.as_ref());
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Opened<'a> {
    pub kind: Kind,
    pub sequence: u64,
    pub payload: &'a [u8],
}

/// Authenticates and decrypts incoming packets.
pub struct Opener {
    secret: Secret,
    /// Keys next to the newest authentic packet's epoch.
    keys: Vec<EpochKey>,
    replay: ReplayWindow,
}

impl Opener {
    pub fn new(secret: Secret) -> Self {
        Self {
            secret,
            keys: Vec::new(),
            replay: ReplayWindow::new(),
        }
    }

    /// Decrypts in place. A packet that fails changes nothing about later ones.
    pub fn open<'a>(&mut self, datagram: &'a mut [u8]) -> Result<Opened<'a>> {
        if datagram.len() < HEADER_LEN + TAG_LEN || datagram.len() > MAX_DATAGRAM {
            return Err(ProtoError::Malformed);
        }
        let (header, body) = datagram.split_at_mut(HEADER_LEN);
        if header[0] != VERSION {
            return Err(ProtoError::Version(header[0]));
        }
        let kind = Kind::from_byte(header[1])?;
        let mut sequence = [0; 8];
        sequence.copy_from_slice(&header[2..]);
        let sequence = u64::from_be_bytes(sequence);
        if !self.replay.is_new(sequence) {
            return Err(ProtoError::Replayed);
        }

        // Only neighbouring epochs are possible, so forged numbers cannot make us derive and
        // hold more than three keys.
        let epoch = sequence / PACKETS_PER_KEY;
        let newest = self.replay.newest.unwrap_or(0) / PACKETS_PER_KEY;
        if epoch.abs_diff(newest) > 1 {
            return Err(ProtoError::Authentication);
        }
        let key = match self.keys.iter().position(|k| k.epoch == epoch) {
            Some(found) => &self.keys[found],
            None => {
                self.keys.retain(|k| k.epoch.abs_diff(newest) <= 1);
                self.keys.push(self.secret.key(epoch)?);
                &self.keys[self.keys.len() - 1]
            }
        };
        let payload = key
            .key
            .open_in_place(key.nonce(sequence), Aad::from(&*header), body)
            .map_err(|_| ProtoError::Authentication)?;
        // Only authentic packets may move the window.
        self.replay.record(sequence);
        Ok(Opened {
            kind,
            sequence,
            payload,
        })
    }
}

/// Remembers which of the last [`REPLAY_WINDOW`] sequence numbers were used.
struct ReplayWindow {
    newest: Option<u64>,
    seen: [u64; (REPLAY_WINDOW / 64) as usize],
}

impl ReplayWindow {
    fn new() -> Self {
        Self {
            newest: None,
            seen: [0; (REPLAY_WINDOW / 64) as usize],
        }
    }

    fn slot(sequence: u64) -> (usize, u64) {
        let bit = sequence % REPLAY_WINDOW;
        ((bit / 64) as usize, 1 << (bit % 64))
    }

    fn is_new(&self, sequence: u64) -> bool {
        let Some(newest) = self.newest else {
            return true;
        };
        if sequence > newest {
            return true;
        }
        let (word, mask) = Self::slot(sequence);
        newest - sequence < REPLAY_WINDOW && self.seen[word] & mask == 0
    }

    fn record(&mut self, sequence: u64) {
        match self.newest {
            Some(newest) if sequence <= newest => {}
            Some(newest) if sequence - newest < REPLAY_WINDOW => {
                // These slots still describe numbers that just left the window.
                for skipped in newest + 1..sequence {
                    let (word, mask) = Self::slot(skipped);
                    self.seen[word] &= !mask;
                }
                self.newest = Some(sequence);
            }
            _ => {
                self.seen.fill(0);
                self.newest = Some(sequence);
            }
        }
        let (word, mask) = Self::slot(sequence);
        self.seen[word] |= mask;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Sealer, Opener) {
        let secret = [7; 32];
        (
            Sealer::new(Secret::new(&secret)).unwrap(),
            Opener::new(Secret::new(&secret)),
        )
    }

    fn sealed(sealer: &mut Sealer, payload: &[u8]) -> Vec<u8> {
        let mut datagram = Vec::new();
        sealer.seal(Kind::Video, payload, &mut datagram).unwrap();
        datagram
    }

    #[test]
    fn round_trip() {
        let (mut sealer, mut opener) = pair();
        for payload in [&b""[..], b"x", &[9; MAX_PAYLOAD]] {
            let mut datagram = Vec::new();
            sealer.seal(Kind::Input, payload, &mut datagram).unwrap();
            assert!(datagram.len() <= MAX_DATAGRAM);
            let opened = opener.open(&mut datagram).unwrap();
            assert_eq!((opened.kind, opened.payload), (Kind::Input, payload));
        }
    }

    #[test]
    fn payload_is_not_readable_on_the_wire() {
        let (mut sealer, _) = pair();
        let datagram = sealed(&mut sealer, b"secret keystrokes");
        assert!(!datagram.windows(6).any(|w| w == b"secret"));
    }

    #[test]
    fn oversized_payload_is_refused() {
        let (mut sealer, _) = pair();
        let result = sealer.seal(Kind::Video, &[0; MAX_PAYLOAD + 1], &mut Vec::new());
        assert_eq!(result, Err(ProtoError::Size));
    }

    #[test]
    fn replay_is_refused() {
        let (mut sealer, mut opener) = pair();
        let datagram = sealed(&mut sealer, b"click");
        assert!(opener.open(&mut datagram.clone()).is_ok());
        assert_eq!(
            opener.open(&mut datagram.clone()),
            Err(ProtoError::Replayed)
        );
    }

    #[test]
    fn reordering_inside_the_window_is_fine_and_older_is_not() {
        let (mut sealer, mut opener) = pair();
        let count = REPLAY_WINDOW as usize + 1;
        let mut all: Vec<_> = (0..count).map(|_| sealed(&mut sealer, b"p")).collect();
        assert!(opener.open(&mut all[count - 1]).is_ok());
        assert_eq!(opener.open(&mut all[0]), Err(ProtoError::Replayed));
        for datagram in all[1..count - 1].iter().rev() {
            assert!(opener.open(&mut datagram.clone()).is_ok());
        }
        for datagram in &all[1..count - 1] {
            assert_eq!(
                opener.open(&mut datagram.clone()),
                Err(ProtoError::Replayed)
            );
        }
    }

    #[test]
    fn every_flipped_bit_is_detected() {
        let (mut sealer, mut opener) = pair();
        let good = sealed(&mut sealer, b"payload");
        for bit in 0..good.len() * 8 {
            let mut bad = good.clone();
            bad[bit / 8] ^= 1 << (bit % 8);
            assert!(opener.open(&mut bad).is_err(), "bit {bit}");
        }
        // None of the forgeries blocked the real packet.
        assert!(opener.open(&mut good.clone()).is_ok());
    }

    #[test]
    fn another_key_cannot_open_it() {
        let (mut sealer, _) = pair();
        let mut datagram = sealed(&mut sealer, b"p");
        let mut other = Opener::new(Secret::new(&[8; 32]));
        assert_eq!(other.open(&mut datagram), Err(ProtoError::Authentication));
    }

    #[test]
    fn keys_change_without_losing_reordered_packets() {
        let secret = [7; 32];
        let start = PACKETS_PER_KEY - 2;
        let mut sealer = Sealer::starting_at(Secret::new(&secret), start).unwrap();
        let mut opener = Opener::new(Secret::new(&secret));
        let mut all: Vec<_> = (0..4).map(|_| sealed(&mut sealer, b"p")).collect();
        assert_eq!(sealer.key.epoch, 1);
        for index in [0, 2, 1, 3] {
            assert!(opener.open(&mut all[index]).is_ok(), "packet {index}");
        }
        assert_ne!(opener.keys[0].iv, opener.keys[1].iv);
    }

    #[test]
    fn forged_epochs_do_not_pile_up_keys() {
        let (mut sealer, mut opener) = pair();
        let good = sealed(&mut sealer, b"p");
        for epoch in 0..100u64 {
            let mut forged = good.clone();
            forged[2..HEADER_LEN].copy_from_slice(&(epoch * PACKETS_PER_KEY + 5).to_be_bytes());
            assert!(opener.open(&mut forged).is_err());
        }
        assert!(opener.keys.len() <= 3);
        assert!(opener.open(&mut good.clone()).is_ok());
    }
}
