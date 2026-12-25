//! The messages of the shared clipboard.
//!
//! The viewer opens one stream for the whole session. Both sides first send a [`Hello`] on it and
//! then an [`Offer`] for each copy. Whoever pastes opens a stream of its own for each [`Request`];
//! the answer is a [`Reply`] and the bytes that it announces.

use crate::{Error, Result, names};
use std::collections::HashSet;

const MAGIC: [u8; 4] = *b"TCLP";
const VERSION: u8 = 1;
/// Text up to this size is sent when it is copied, everything else when it is pasted.
pub const MAX_INLINE: usize = 64 * 1024;
/// Most that one copied text or picture may take. A raw picture of an 8K screen has 133 MB.
pub const MAX_CONTENT: u64 = 160 << 20;
pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_LISTING: u64 = 32 << 20;

/// Which directions a side permits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hello {
    pub sends: bool,
    pub receives: bool,
}

impl Hello {
    pub const LEN: usize = 6;

    pub fn encode(self) -> [u8; Self::LEN] {
        let [a, b, c, d] = MAGIC;
        let flags = u8::from(self.sends) | u8::from(self.receives) << 1;
        [a, b, c, d, VERSION, flags]
    }

    pub fn parse(bytes: [u8; Self::LEN]) -> Result<Self> {
        let [a, b, c, d, version, flags] = bytes;
        if [a, b, c, d] != MAGIC || version != VERSION || flags > 3 {
            return Err(Error::Protocol);
        }
        Ok(Self {
            sends: flags & 1 != 0,
            receives: flags & 2 != 0,
        })
    }
}

/// The kinds of content that Tether passes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Format {
    /// UTF-16, without a zero at the end.
    Text = 1,
    Html = 2,
    Rtf = 4,
    Png = 8,
    Dib = 16,
    Files = 32,
}

impl Format {
    pub const ALL: [Self; 6] = [
        Self::Files,
        Self::Text,
        Self::Html,
        Self::Rtf,
        Self::Png,
        Self::Dib,
    ];

    fn parse(byte: u8) -> Result<Self> {
        let mut all = Self::ALL.into_iter();
        all.find(|f| *f as u8 == byte).ok_or(Error::Protocol)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Formats(u8);

impl Formats {
    pub fn add(&mut self, format: Format) {
        self.0 |= format as u8;
    }

    pub fn has(self, format: Format) -> bool {
        self.0 & format as u8 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl FromIterator<Format> for Formats {
    fn from_iter<T: IntoIterator<Item = Format>>(all: T) -> Self {
        let mut formats = Self::default();
        all.into_iter().for_each(|f| formats.add(f));
        formats
    }
}

/// What was copied. Without formats, there is nothing to paste any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub id: u64,
    pub formats: Formats,
    /// The text itself, if it is short.
    pub text: Option<Vec<u8>>,
}

impl Offer {
    const HEADER: usize = 10;
    pub const MAX_LEN: usize = Self::HEADER + MAX_INLINE;

    pub fn encode(&self) -> Vec<u8> {
        let text = self.text.as_deref();
        let mut out = Vec::with_capacity(Self::HEADER + text.map_or(0, <[u8]>::len));
        out.extend(self.id.to_be_bytes());
        out.push(self.formats.0);
        out.push(text.is_some().into());
        out.extend(text.unwrap_or_default());
        out
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut input = Input(bytes);
        let id = input.u64()?;
        let formats = Formats(input.u8()?);
        let has_text = input.u8()?;
        let known = Format::ALL.into_iter().collect::<Formats>().0;
        let fits = match has_text {
            0 => input.0.is_empty(),
            1 => {
                formats.has(Format::Text)
                    && input.0.len() <= MAX_INLINE
                    && input.0.len().is_multiple_of(2)
            }
            _ => false,
        };
        if !fits || formats.0 & !known != 0 {
            return Err(Error::Protocol);
        }
        Ok(Self {
            id,
            formats,
            text: (has_text == 1).then(|| input.0.to_vec()),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// Anything but files.
    Content(Format),
    /// The names and sizes of all copied files and folders.
    Listing,
    /// A file by its place in a listing. The number of that listing comes with it, because the
    /// files may have changed since.
    File {
        listing: u32,
        index: u32,
        offset: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub offer: u64,
    pub wanted: Wanted,
}

impl Request {
    pub const LEN: usize = 25;
    const LISTING: u8 = 0x40;
    const FILE: u8 = 0x41;

    pub fn encode(&self) -> [u8; Self::LEN] {
        let (kind, listing, index, offset) = match self.wanted {
            Wanted::Content(format) => (format as u8, 0, 0, 0),
            Wanted::Listing => (Self::LISTING, 0, 0, 0),
            Wanted::File {
                listing,
                index,
                offset,
            } => (Self::FILE, listing, index, offset),
        };
        let mut out = [0; Self::LEN];
        out[..8].copy_from_slice(&self.offer.to_be_bytes());
        out[8] = kind;
        out[9..13].copy_from_slice(&listing.to_be_bytes());
        out[13..17].copy_from_slice(&index.to_be_bytes());
        out[17..].copy_from_slice(&offset.to_be_bytes());
        out
    }

    pub fn parse(bytes: [u8; Self::LEN]) -> Result<Self> {
        let mut input = Input(&bytes);
        let (offer, kind) = (input.u64()?, input.u8()?);
        let (listing, index, offset) = (input.u32()?, input.u32()?, input.u64()?);
        let wanted = match kind {
            Self::FILE => Wanted::File {
                listing,
                index,
                offset,
            },
            _ if (listing, index, offset) != (0, 0, 0) => return Err(Error::Protocol),
            Self::LISTING => Wanted::Listing,
            _ => match Format::parse(kind)? {
                Format::Files => return Err(Error::Protocol),
                format => Wanted::Content(format),
            },
        };
        Ok(Self { offer, wanted })
    }
}

/// `Ok` holds how many bytes follow.
pub struct Reply(pub Result<u64>);

impl Reply {
    pub const LEN: usize = 9;

    pub fn encode(&self) -> [u8; Self::LEN] {
        let (status, size) = match self.0 {
            Ok(size) => (0, size),
            Err(Error::Gone) => (1, 0),
            Err(Error::TooBig) => (2, 0),
            Err(_) => (3, 0),
        };
        let mut out = [status; Self::LEN];
        out[1..].copy_from_slice(&size.to_be_bytes());
        out
    }

    pub fn parse(bytes: [u8; Self::LEN]) -> Result<Self> {
        let mut input = Input(&bytes);
        let (status, size) = (input.u8()?, input.u64()?);
        Ok(Self(match status {
            0 => Ok(size),
            1 => Err(Error::Gone),
            2 => Err(Error::TooBig),
            3 => Err(Error::Failed),
            _ => return Err(Error::Protocol),
        }))
    }
}

/// A file or folder in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Relative, with backslashes, and checked by [`names::is_safe`].
    pub path: String,
    pub folder: bool,
    pub size: u64,
    /// As Windows counts it: in steps of 100 ns since 1601.
    pub modified: u64,
}

pub fn encode_listing(number: u32, entries: &[Entry]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend(number.to_be_bytes());
    out.extend((entries.len() as u32).to_be_bytes());
    for entry in entries {
        out.push(entry.folder.into());
        out.extend(entry.size.to_be_bytes());
        out.extend(entry.modified.to_be_bytes());
        out.extend((entry.path.len() as u16).to_be_bytes());
        out.extend(entry.path.as_bytes());
        if out.len() as u64 > MAX_LISTING {
            return Err(Error::TooBig);
        }
    }
    Ok(out)
}

/// Refuses the whole listing if a single path in it could end up outside of the folder that the
/// user pastes into, or could surprise Windows in any other way.
pub fn parse_listing(bytes: &[u8]) -> Result<(u32, Vec<Entry>)> {
    let mut input = Input(bytes);
    let (number, count) = (input.u32()?, input.u32()? as usize);
    if count > MAX_ENTRIES {
        return Err(Error::Protocol);
    }
    let mut entries = Vec::new();
    // Lowercase, and whether it is a folder.
    let mut seen: HashSet<String> = HashSet::new();
    let mut folders: HashSet<String> = HashSet::new();
    for _ in 0..count {
        let folder = match input.u8()? {
            0 => false,
            1 => true,
            _ => return Err(Error::Protocol),
        };
        let (size, modified) = (input.u64()?, input.u64()?);
        let len = input.u16()?;
        let path = str::from_utf8(input.take(len.into())?).map_err(|_| Error::Protocol)?;
        let key = path.to_lowercase();
        // A folder comes before what is in it.
        let placed = key
            .rsplit_once('\\')
            .is_none_or(|(parent, _)| folders.contains(parent));
        if !names::is_safe(path) || !placed || (folder && size != 0) || size > i64::MAX as u64 {
            return Err(Error::Protocol);
        }
        if folder {
            folders.insert(key.clone());
        }
        if !seen.insert(key) {
            return Err(Error::Protocol);
        }
        entries.push(Entry {
            path: path.into(),
            folder,
            size,
            modified,
        });
    }
    if !input.0.is_empty() {
        return Err(Error::Protocol);
    }
    Ok((number, entries))
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or(Error::Protocol)?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| Error::Protocol)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(u8::from_be_bytes(self.array()?))
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.array()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, folder: bool) -> Entry {
        Entry {
            path: path.into(),
            folder,
            size: if folder { 0 } else { 5 << 32 },
            modified: 7,
        }
    }

    #[test]
    fn messages_survive_the_trip() {
        for (sends, receives) in [(true, false), (false, true), (true, true)] {
            let hello = Hello { sends, receives };
            assert_eq!(Hello::parse(hello.encode()).unwrap(), hello);
        }
        for text in [None, Some(vec![]), Some(b"a\0b\0".to_vec())] {
            let offer = Offer {
                id: 1 << 40,
                formats: [Format::Text, Format::Png].into_iter().collect(),
                text,
            };
            assert_eq!(Offer::parse(&offer.encode()).unwrap(), offer);
        }
        let file = Wanted::File {
            listing: 3,
            index: 70_000,
            offset: 5 << 32,
        };
        for wanted in [Wanted::Content(Format::Dib), Wanted::Listing, file] {
            let request = Request { offer: 9, wanted };
            assert_eq!(Request::parse(request.encode()).unwrap(), request);
        }
        assert_eq!(Reply::parse(Reply(Ok(5)).encode()).unwrap().0.unwrap(), 5);
        let gone = Reply::parse(Reply(Err(Error::Gone)).encode()).unwrap().0;
        assert!(matches!(gone, Err(Error::Gone)));
        let entries = [entry("a", true), entry("a\\ä.txt", false)];
        let bytes = encode_listing(4, &entries).unwrap();
        assert_eq!(parse_listing(&bytes).unwrap(), (4, entries.to_vec()));
    }

    #[test]
    fn hostile_messages_are_refused() {
        let mut other_version = Hello {
            sends: true,
            receives: true,
        }
        .encode();
        other_version[4] += 1;
        assert!(Hello::parse(other_version).is_err());
        assert!(Hello::parse(*b"TCLP\x01\x04").is_err());

        let offer = |formats, has_text, text: &[u8]| {
            let mut bytes = vec![0; 8];
            bytes.extend([formats, has_text]);
            bytes.extend(text);
            Offer::parse(&bytes)
        };
        assert!(offer(1, 1, b"ab").is_ok());
        assert!(offer(1, 1, b"abc").is_err(), "half a character");
        assert!(offer(2, 1, b"ab").is_err(), "text that is not offered");
        assert!(offer(1, 0, b"ab").is_err(), "left over bytes");
        assert!(offer(1, 2, b"").is_err());
        assert!(offer(64, 0, b"").is_err(), "unknown format");
        assert!(offer(1, 1, &vec![0; MAX_INLINE + 2]).is_err());
        assert!(Offer::parse(&[0; 9]).is_err());

        for kind in [0, 3, 32, 0x42, 255] {
            let mut bytes = [0; Request::LEN];
            bytes[8] = kind;
            assert!(Request::parse(bytes).is_err(), "{kind}");
        }
        assert!(Reply::parse([9; Reply::LEN]).is_err());
    }

    #[test]
    fn hostile_listings_are_refused() {
        let refused = |entries: &[Entry]| {
            let bytes = encode_listing(0, entries).unwrap();
            assert!(parse_listing(&bytes).is_err(), "{entries:?}");
        };
        refused(&[entry("..\\a", false)]);
        refused(&[entry("C:\\a", false)]);
        refused(&[entry("a\\b", false)]);
        refused(&[entry("a", false), entry("a\\b", false)]);
        refused(&[entry("a", true), entry("A", false)]);
        refused(&[Entry {
            size: u64::MAX,
            ..entry("a", false)
        }]);

        let good = encode_listing(0, &[entry("a", false)]).unwrap();
        for len in 0..good.len() {
            assert!(parse_listing(&good[..len]).is_err());
        }
        let mut longer = good.clone();
        longer.push(0);
        assert!(parse_listing(&longer).is_err());
        // It must not reserve memory for entries that are only claimed.
        let mut many = good;
        many[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(parse_listing(&many).is_err());
    }

    /// Changes every byte of good messages, which must never panic.
    #[test]
    fn damaged_messages_do_no_harm() {
        let listing = encode_listing(1, &[entry("a", true), entry("a\\b", false)]).unwrap();
        for at in 0..listing.len() {
            for value in 0..=255 {
                let mut bytes = listing.clone();
                bytes[at] = value;
                if let Ok((_, entries)) = parse_listing(&bytes) {
                    assert!(entries.iter().all(|e| names::is_safe(&e.path)));
                }
                let _ = Offer::parse(&bytes);
            }
        }
    }
}
