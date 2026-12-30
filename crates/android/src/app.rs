//! What lives as long as the app does: this device on the network, and the news for Kotlin.

use crate::lock;
use crate::panel::Panel;
use crate::play::{Play, Wishes};
use ndk::native_window::NativeWindow;
use net::discovery::{Change, Discovery};
use net::{DeviceId, Node, PORT, Pin, Result, Store};
use std::collections::BTreeMap;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

/// Between the words of one piece of news. Names from the network cannot contain it, because
/// control characters are taken out of them.
pub const SEPARATOR: char = '\u{1f}';
const DISCOVERY_RETRY: Duration = Duration::from_secs(5);
/// Starting from scratch takes a machine about a minute.
const WAKE_LIMIT: Duration = Duration::from_secs(90);
const ANSWER_LIMIT: Duration = Duration::from_secs(2);
const LOOK_INTERVAL: Duration = Duration::from_secs(1);
const LOOKS_PER_CALL: u32 = 2;
pub const ASLEEP: &str = "it did not wake up. Wake-on-LAN has to be allowed in its firmware and in \
                          Windows, and it must be asleep, not switched off at the wall";

#[derive(Clone)]
pub struct News(Sender<String>);

impl News {
    pub fn tell(&self, words: &[&str]) {
        let _ = self.0.send(words.join(&SEPARATOR.to_string()));
    }
}

/// Where the paired devices are or were.
#[derive(Clone, Default)]
pub struct Reach {
    /// Those that announce themselves on this network.
    found: Arc<Mutex<BTreeMap<DeviceId, Vec<SocketAddr>>>>,
    /// Addresses or names that have worked before.
    known: Arc<Mutex<BTreeMap<DeviceId, Vec<String>>>>,
}

impl Reach {
    pub async fn addresses(&self, id: DeviceId) -> Vec<SocketAddr> {
        let mut all = lock(&self.found).get(&id).cloned().unwrap_or_default();
        let known = lock(&self.known).get(&id).cloned().unwrap_or_default();
        all.extend(resolve(known).await);
        all.sort();
        all.dedup();
        all
    }

    fn helpers(&self, node: &Node, sleeper: DeviceId) -> Vec<DeviceId> {
        let devices = node.store().devices().unwrap_or_default();
        let ids = devices.into_iter().map(|device| device.id);
        ids.filter(|&id| id != sleeper).collect()
    }

    /// Whether there is any hope.
    pub fn can_wake(&self, node: &Node, id: DeviceId) -> bool {
        node.store().sleeper(id).is_some() || !self.helpers(node, id).is_empty()
    }

    /// Calls until the device answers. We call ourselves, which works on its own network, and ask
    /// every other paired device to call, which works from anywhere.
    pub async fn wake(&self, node: &Node, id: DeviceId) -> bool {
        let began = Instant::now();
        while began.elapsed() < WAKE_LIMIT {
            if let Some(sleeper) = node.store().sleeper(id) {
                let _ = tokio::task::spawn_blocking(move || sleeper.wake()).await;
            }
            let mut asking = JoinSet::new();
            for helper in self.helpers(node, id) {
                let (reach, node) = (self.clone(), node.clone());
                asking.spawn(async move {
                    let at = reach.addresses(helper).await;
                    let _ = node.wake_through(&at, helper, id).await;
                });
            }
            // Its addresses may only be known once it is awake.
            for _ in 0..LOOKS_PER_CALL {
                let addresses = self.addresses(id).await;
                let answer = timeout(ANSWER_LIMIT, node.greet(&addresses, id)).await;
                if matches!(answer, Ok(Ok(()))) {
                    return true;
                }
                tokio::time::sleep(LOOK_INTERVAL).await;
            }
        }
        false
    }
}

pub struct App {
    pub runtime: Runtime,
    pub node: Node,
    news: News,
    waiting: Mutex<Receiver<String>>,
    reach: Reach,
    waking: Mutex<Option<JoinHandle<()>>>,
    play: Mutex<Option<Play>>,
    panel: Mutex<Option<Panel>>,
}

impl App {
    pub fn start(folder: &str, key: &[u8; 32], name: &str) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let store = Store::with_key(folder, key)?;
        let (node, mut events) = {
            let _inside = runtime.enter();
            Node::bind(([0, 0, 0, 0], 0).into(), name, store)?
        };
        // Nobody views a phone. Dropping a session closes it.
        runtime.spawn(async move { while events.recv().await.is_some() {} });
        let (sender, receiver) = channel();
        let app = Self {
            node,
            news: News(sender),
            waiting: Mutex::new(receiver),
            reach: Reach::default(),
            waking: Mutex::default(),
            play: Mutex::default(),
            panel: Mutex::default(),
            runtime,
        };
        app.runtime.spawn(watch(
            app.node.clone(),
            app.reach.found.clone(),
            app.news.clone(),
        ));
        Ok(app)
    }

    /// Waits for the next piece of news. For a single thread.
    pub fn next(&self) -> Option<String> {
        lock(&self.waiting).recv().ok()
    }

    /// `target` is the id of a device that was found, or an address.
    pub fn pair(&self, target: String, pin: &str) {
        let (node, news) = (self.node.clone(), self.news.clone());
        let pin = match pin.parse::<Pin>() {
            Ok(pin) => pin,
            Err(error) => return news.tell(&["unpaired", &error.to_string()]),
        };
        let id = target.parse::<DeviceId>().ok();
        let found = id.and_then(|id| lock(&self.reach.found).get(&id).cloned());
        self.runtime.spawn(async move {
            let addresses = match found {
                Some(addresses) => addresses,
                None => resolve(vec![target]).await,
            };
            match node.pair(&addresses, id, &pin).await {
                Ok(device) => {
                    let id = device.id.to_string();
                    news.tell(&["paired", &id, &device.name, &list(&addresses)]);
                    // It may tell how to wake it. If not, that can wait.
                    let _ = node.greet(&addresses, device.id).await;
                }
                Err(error) => news.tell(&["unpaired", &error.to_string()]),
            }
        });
    }

    /// Remembers where a device was. Kotlin keeps this on disk.
    pub fn know(&self, id: DeviceId, addresses: Vec<String>) {
        lock(&self.reach.known).insert(id, addresses);
    }

    /// Asks a device whether it is awake, for networks where devices cannot announce themselves,
    /// such as Tailscale. It also tells us how to wake it the next time.
    pub fn look(&self, id: DeviceId) {
        let (reach, node, news) = (self.reach.clone(), self.node.clone(), self.news.clone());
        self.runtime.spawn(async move {
            let addresses = reach.addresses(id).await;
            let answer = timeout(ANSWER_LIMIT, node.greet(&addresses, id)).await;
            let word = if matches!(answer, Ok(Ok(()))) {
                "awake"
            } else {
                "silent"
            };
            news.tell(&[word, &id.to_string()]);
        });
    }

    /// Wakes a device. How it goes comes as news.
    pub fn wake(&self, id: DeviceId) {
        self.stop_waking();
        let (reach, node, news) = (self.reach.clone(), self.node.clone(), self.news.clone());
        let task = self.runtime.spawn(async move {
            let text = id.to_string();
            if !reach.can_wake(&node, id) {
                return news.tell(&[
                    "asleep",
                    &text,
                    "it has never told how to wake it. Connect to it once while it is awake",
                ]);
            }
            news.tell(&["waking", &text]);
            if reach.wake(&node, id).await {
                news.tell(&["awake", &text]);
            } else {
                news.tell(&["asleep", &text, ASLEEP]);
            }
        });
        *lock(&self.waking) = Some(task);
    }

    pub fn stop_waking(&self) {
        if let Some(task) = lock(&self.waking).take() {
            task.abort();
        }
    }

    /// Opens the panel of a device and keeps it open. How it goes comes as news.
    pub fn open_panel(&self, id: DeviceId) {
        let mut panel = lock(&self.panel);
        if panel.as_ref().is_none_or(|open| open.id != id) {
            // The old one first, so that its news cannot come after those of the new one.
            *panel = None;
            let (node, reach) = (self.node.clone(), self.reach.clone());
            *panel = Some(Panel::start(
                &self.runtime,
                node,
                reach,
                id,
                self.news.clone(),
            ));
        }
    }

    pub fn close_panel(&self) {
        *lock(&self.panel) = None;
    }

    pub fn ask_panel(&self, json: String) {
        if let Some(panel) = &*lock(&self.panel) {
            panel.send(json);
        }
    }

    /// Starts showing a device.
    pub fn play(&self, id: DeviceId, window: NativeWindow, wishes: Wishes) {
        self.stop();
        self.stop_waking();
        let play = Play::start(
            self,
            id,
            self.reach.clone(),
            window,
            wishes,
            self.news.clone(),
        );
        *lock(&self.play) = Some(play);
    }

    /// Returns when nothing uses the surface any more.
    pub fn stop(&self) {
        let play = lock(&self.play).take();
        if let Some(play) = play {
            play.stop(self);
        }
    }

    pub fn with_play<T>(&self, use_it: impl FnOnce(&Play) -> T) -> Option<T> {
        lock(&self.play).as_ref().map(use_it)
    }
}

pub fn list(addresses: &[SocketAddr]) -> String {
    let all: Vec<_> = addresses.iter().map(ToString::to_string).collect();
    all.join(",")
}

/// Addresses or names, with or without a port.
pub async fn resolve(texts: Vec<String>) -> Vec<SocketAddr> {
    let work = move || {
        let mut all = Vec::new();
        for text in texts.iter().map(|text| text.trim()) {
            match text.parse() {
                Ok(address) => all.push(address),
                Err(_) if text.contains(':') => {
                    all.extend(text.to_socket_addrs().into_iter().flatten());
                }
                Err(_) => all.extend((text, PORT).to_socket_addrs().into_iter().flatten()),
            }
        }
        all
    };
    tokio::task::spawn_blocking(work).await.unwrap_or_default()
}

/// Keeps `found` up to date. Android may refuse at first, while there is no network.
async fn watch(node: Node, found: Arc<Mutex<BTreeMap<DeviceId, Vec<SocketAddr>>>>, news: News) {
    loop {
        if let Ok(mut discovery) = Discovery::start(node.id(), "", None) {
            while let Some(change) = discovery.next().await {
                match change {
                    Change::Found(new) => {
                        let id = new.device.id;
                        lock(&found).insert(id, new.addresses.clone());
                        let addresses = list(&new.addresses);
                        let newer = new.version.filter(|version| version.is_newer());
                        let newer = newer.map_or(String::new(), |version| version.to_string());
                        news.tell(&[
                            "found",
                            &id.to_string(),
                            &new.device.name,
                            &addresses,
                            &newer,
                        ]);
                    }
                    Change::Lost(id) => {
                        lock(&found).remove(&id);
                        news.tell(&["lost", &id.to_string()]);
                    }
                }
            }
        }
        tokio::time::sleep(DISCOVERY_RETRY).await;
    }
}
