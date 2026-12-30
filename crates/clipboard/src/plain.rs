//! For Android, whose clipboard takes only finished content: text and pictures come over as soon as
//! they are copied on the PC, and not when somebody pastes.

use crate::link::{self, Copied, Offered};
use crate::wire::{Format, Formats, Hello, MAX_INLINE, Wanted};
use crate::{Error, dib};
use net::Connection;
use net::media::Role;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, spawn_blocking};

/// Larger pictures are left out: a phone has to hold them in memory. One of an 8K screen as PNG
/// fits, and so does an uncompressed one of a 4K screen.
const MAX_PICTURE: u64 = 64 << 20;
/// Android passes on about a million bytes at most.
const MAX_TEXT: u64 = 1 << 20;

/// Something copied. Pictures are whole files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// With `\n` at the end of lines.
    Text(String),
    Png(Vec<u8>),
    Bmp(Vec<u8>),
    /// Text that is too long for Android.
    LongText,
}

/// The clipboard of one session, on the side of the viewer. Ends when dropped.
pub struct Plain {
    copies: UnboundedSender<Copied>,
    link: JoinHandle<()>,
}

/// `show` gets what is copied on the host, on some other thread. The host waits for the first
/// [`Plain::copy`] before it says what it had, so call that right away, if only with `None`.
/// Must be called inside a Tokio runtime.
pub fn start_plain(
    connection: &Connection,
    show: impl Fn(Content) + Send + Sync + 'static,
) -> Plain {
    let (copies, copied) = unbounded_channel();
    let connection = connection.clone();
    let newest = Arc::new(AtomicU64::new(0));
    // Held while `show` runs, so that an older copy cannot come after a newer one.
    let show = Arc::new(Mutex::new(show));
    let link = tokio::spawn(async move {
        let allow = Hello {
            sends: true,
            receives: true,
        };
        let _ = link::run(connection, Role::Viewer, allow, copied, move |offered| {
            let number = newest.fetch_add(1, SeqCst) + 1;
            let (newest, show) = (newest.clone(), show.clone());
            // It waits for the network.
            spawn_blocking(move || {
                let content = fetch(&offered);
                let show = show.lock().unwrap_or_else(PoisonError::into_inner);
                if newest.load(SeqCst) == number
                    && let Some(content) = content
                {
                    show(content);
                }
            });
        })
        .await;
    });
    Plain { copies, link }
}

impl Plain {
    /// Offers this to the host. `None` says that there is nothing.
    pub fn copy(&self, content: Option<Content>) {
        let (format, bytes) = match content {
            Some(Content::Text(text)) => (Some(Format::Text), to_windows(&text)),
            Some(Content::Png(file)) => (Some(Format::Png), file),
            _ => (None, Vec::new()),
        };
        let short = format == Some(Format::Text) && bytes.len() <= MAX_INLINE;
        let _ = self.copies.send(Copied {
            formats: Formats::from_iter(format),
            text: short.then(|| bytes.clone()),
            files: Vec::new(),
            cut: None,
            read: Arc::new(move |wanted| {
                if format == Some(wanted) {
                    Ok(bytes.clone())
                } else {
                    Err(Error::Gone)
                }
            }),
        });
    }
}

impl Drop for Plain {
    fn drop(&mut self) {
        self.link.abort();
    }
}

fn fetch(Offered { offer, remote }: &Offered) -> Option<Content> {
    let bring = |format, limit| {
        let wanted = Wanted::Content(format);
        remote.fetch(offer.id, wanted).read_all(limit)
    };
    // What a program copies as text and as a picture of it is text.
    if offer.formats.has(Format::Text) {
        let bytes = match &offer.text {
            Some(text) => Ok(text.clone()),
            None => bring(Format::Text, MAX_TEXT),
        };
        return match bytes {
            Ok(bytes) => Some(Content::Text(from_windows(&bytes))).filter(|c| !c.is_empty()),
            Err(Error::TooBig) => Some(Content::LongText),
            Err(_) => None,
        };
    }
    if offer.formats.has(Format::Png) {
        let file = bring(Format::Png, MAX_PICTURE).ok()?;
        return file
            .starts_with(b"\x89PNG\r\n\x1a\n")
            .then_some(Content::Png(file));
    }
    let dib = offer.formats.has(Format::Dib);
    let picture = dib
        .then(|| bring(Format::Dib, MAX_PICTURE).ok())
        .flatten()?;
    Some(Content::Bmp(dib::to_file(&picture)?))
}

impl Content {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Text(text) if text.is_empty())
    }
}

/// UTF-16 with `\r\n`, as Windows has it.
fn to_windows(text: &str) -> Vec<u8> {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn from_windows(bytes: &[u8]) -> String {
    let (units, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    let end = units.iter().position(|unit| *unit == 0);
    String::from_utf16_lossy(&units[..end.unwrap_or(units.len())]).replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use net::{Event, Node, Store};
    use std::time::Duration;
    use tokio::time::timeout;

    #[test]
    fn text_survives_the_way_to_windows_and_back() {
        let text = "one\ntwo\r\nthrée 🙂";
        assert_eq!(from_windows(&to_windows(text)), "one\ntwo\nthrée 🙂");
        assert_eq!(&to_windows("a\n"), b"a\0\r\0\n\0");
        assert_eq!(from_windows(b"a\0\0\0b\0"), "a", "ends at the zero");
    }

    /// The whole way over the network, with a pretended Windows on the other end.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_and_a_pc_share_copies() {
        let soon = Duration::from_secs(10);
        let folder = std::env::temp_dir().join(format!("tether-plain-{}", std::process::id()));
        let node = |name: &str| {
            let store = Store::with_key(folder.join(name), &[7; 32]).unwrap();
            Node::bind(([127, 0, 0, 1], 0).into(), name, store).unwrap()
        };
        let ((pc, mut events), (phone, _)) = (node("pc"), node("phone"));
        let pin = pc.show_pin().unwrap();
        let address = [pc.address().unwrap()];
        phone.pair(&address, None, &pin).await.unwrap();
        let session = phone.connect(&address, pc.id()).await.unwrap();
        let host = loop {
            if let Some(Event::Connected(host)) = events.recv().await {
                break host.connection;
            }
        };

        let (arrive, mut arrived) = unbounded_channel();
        let plain = start_plain(&session.connection, move |content| {
            let _ = arrive.send(content);
        });
        let (copy, copies) = unbounded_channel();
        let (offer, mut offers) = unbounded_channel();
        let allow = Hello {
            sends: true,
            receives: true,
        };
        tokio::spawn(link::run(host, Role::Host, allow, copies, move |offered| {
            let _ = offer.send(offered);
        }));
        let on_pc = |format, bytes: Vec<u8>| Copied {
            formats: Formats::from_iter([format]),
            text: None,
            files: Vec::new(),
            cut: None,
            read: Arc::new(move |_| Ok(bytes.clone())),
        };

        // The PC says what it had only once the phone has nothing.
        copy.send(on_pc(Format::Text, to_windows("one\ntwo")))
            .unwrap();
        plain.copy(None);
        let first = timeout(soon, arrived.recv()).await.unwrap();
        assert_eq!(first, Some(Content::Text("one\ntwo".into())));
        assert!(offers.recv().await.unwrap().offer.formats.is_empty());

        copy.send(on_pc(Format::Text, vec![b'a'; MAX_TEXT as usize + 2]))
            .unwrap();
        let long = timeout(soon, arrived.recv()).await.unwrap();
        assert_eq!(long, Some(Content::LongText));

        let png = b"\x89PNG\r\n\x1a\nand so on".to_vec();
        copy.send(on_pc(Format::Png, b"something else".to_vec()))
            .unwrap();
        copy.send(on_pc(Format::Png, png.clone())).unwrap();
        let picture = timeout(soon, arrived.recv()).await.unwrap();
        assert_eq!(picture, Some(Content::Png(png.clone())));

        plain.copy(Some(Content::Text("hé\n".into())));
        let text = timeout(soon, offers.recv()).await.unwrap().unwrap();
        assert_eq!(text.offer.text, Some(to_windows("hé\n")));
        plain.copy(Some(Content::Png(png.clone())));
        let picture = timeout(soon, offers.recv()).await.unwrap().unwrap();
        let wanted = Wanted::Content(Format::Png);
        let read = move || picture.remote.fetch(picture.offer.id, wanted).read_all(100);
        assert_eq!(spawn_blocking(read).await.unwrap().unwrap(), png);
        let _ = std::fs::remove_dir_all(folder);
    }
}
