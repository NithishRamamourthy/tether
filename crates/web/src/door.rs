//! Who may come in.
//!
//! To this PC's Tether, a browser is a device like any other: it pairs with the code on the PC's
//! screen, stands in the list of paired devices with the same switches, and is refused once it is
//! removed there. Only, a browser cannot keep a device's key safe, so its key stays here in a folder
//! of its own. The browser gets a random token instead, in a cookie that no script can read, and the
//! folder is named after the token's hash. So nothing here is enough to come in with.

use crate::{Error, Options, Result};
use net::{DeviceId, Node, Pin, Store};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Unless the person wants the browser to be remembered. The cookie goes even earlier, with the
/// browser's window.
const SHORT: Duration = Duration::from_secs(12 * 3600);
const LONG: Duration = Duration::from_secs(90 * 24 * 3600);
const UNTIL: &str = "until";

/// A browser that has paired.
pub struct Visitor {
    folder: PathBuf,
}

/// What a newly paired browser has to keep, and for how long.
pub struct Token {
    pub text: String,
    /// `None` until it is closed.
    pub keep: Option<Duration>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unix_time() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs())
}

fn folder(options: &Options, token: &str) -> Option<PathBuf> {
    let is_token = token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit());
    let hash = digest(&SHA256, token.as_bytes());
    is_token.then(|| options.folder.join(hex(hash.as_ref())))
}

/// Lets a browser in with the code on the PC's screen.
pub async fn pair(options: &Options, pin: &str, name: &str, remember: bool) -> Result<Token> {
    let pin: Pin = pin.parse()?;
    let mut token = [0; 32];
    SystemRandom::new()
        .fill(&mut token)
        .map_err(|_| Error::Random)?;
    let text = hex(&token);
    let folder = folder(options, &text).ok_or(Error::Random)?;
    let paired = async {
        // Connections to ourselves only.
        let (node, _) = node((options.open)(&folder)?, name)?;
        let paired = node.pair(&[options.host], None, &pin).await;
        node.shut_down().await;
        paired?;
        let lifetime = if remember { LONG } else { SHORT };
        let until = unix_time() + lifetime.as_secs();
        Ok(std::fs::write(folder.join(UNTIL), until.to_string())?)
    };
    let result = paired.await;
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&folder);
    }
    result.map(|()| Token {
        text,
        keep: remember.then_some(LONG),
    })
}

type Events = tokio::sync::mpsc::Receiver<net::Event>;

fn node(store: Store, name: &str) -> Result<(Node, Events)> {
    let local = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    Ok(Node::bind(local, name, store)?)
}

/// The browser that a token belongs to.
pub fn find(options: &Options, token: &str) -> Option<Visitor> {
    let folder = folder(options, token)?;
    let until = std::fs::read_to_string(folder.join(UNTIL)).ok()?;
    (until.parse::<u64>().ok()? > unix_time()).then_some(Visitor { folder })
}

impl Visitor {
    /// Connects as this browser. This PC's Tether decides whether it still may.
    pub async fn enter(&self, options: &Options) -> Result<(Node, net::Session)> {
        let (node, _) = node((options.open)(&self.folder)?, "Browser")?;
        let pc = node.store().devices()?.pop().ok_or(net::Error::NotPaired)?;
        let session = node.connect(&[options.host], pc.id).await?;
        Ok((node, session))
    }

    /// The browser goes for good. Returns the device that it was.
    pub fn remove(self, options: &Options) -> Option<DeviceId> {
        let id = (options.open)(&self.folder).ok()?.id().ok()?;
        let _ = std::fs::remove_dir_all(&self.folder);
        id
    }
}

/// Removes the browsers whose time is over, and returns the devices that they were.
pub fn sweep(options: &Options) -> Vec<DeviceId> {
    let Ok(all) = std::fs::read_dir(&options.folder) else {
        return Vec::new();
    };
    let folders = all.flatten().map(|entry| entry.path());
    let browsers = folders.filter(|path| path.join(UNTIL).is_file());
    let over = browsers.filter(|path| {
        let until = std::fs::read_to_string(path.join(UNTIL)).ok();
        until.and_then(|t| t.parse::<u64>().ok()).unwrap_or(0) <= unix_time()
    });
    over.filter_map(|folder| Visitor { folder }.remove(options))
        .collect()
}
