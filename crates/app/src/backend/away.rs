//! Devices that are asleep, or not on this network.

use super::{Backend, Shared, State, lock};
use crate::tailscale::{self, Peer, Route};
use crate::{settings::Settings, system};
use net::{Device, DeviceId, Node, PORT};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::{sleep, timeout};

const TAILSCALE_INTERVAL: Duration = Duration::from_secs(15);
const LOOK_INTERVAL: Duration = Duration::from_secs(2);
/// Starting from scratch takes a machine about a minute.
const WAKE_LIMIT: Duration = Duration::from_secs(90);
const WAKE_AGAIN: Duration = Duration::from_secs(5);
const ANSWER_LIMIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Away {
    pub peers: Vec<Peer>,
    /// Devices that have told how to wake them.
    pub wakeable: Vec<DeviceId>,
    /// The one that is being woken, and since when.
    pub waking: Option<(DeviceId, Instant)>,
    /// Devices that answered us, although discovery does not see them.
    pub awake: Vec<DeviceId>,
}

/// The address in the viewer's line about a new connection.
pub fn connected_to(line: &str) -> Option<IpAddr> {
    let (_, address) = line.strip_prefix("Connected to ")?.rsplit_once(" at ")?;
    Some(address.parse::<SocketAddr>().ok()?.ip())
}

impl State {
    /// Where Tailscale has a paired device, if that is online there.
    pub fn on_tailscale(&self, device: &Device, settings: &Settings) -> Option<&Peer> {
        let known = settings.addresses.get(&device.id.to_string());
        let known = known.map_or(&[][..], Vec::as_slice);
        tailscale::find(&self.away.peers, &device.name, known).filter(|peer| peer.online)
    }

    /// Where a paired device may be, for a connection.
    pub(super) fn addresses(&self, settings: &Settings, device: &Device) -> Vec<SocketAddr> {
        let found = self.found.iter().find(|f| f.device.id == device.id);
        if let Some(found) = found {
            return found.addresses.clone();
        }
        let known = settings.addresses.get(&device.id.to_string());
        let mut all = known.cloned().unwrap_or_default();
        self.add_tailscale(&mut all, settings, device);
        all
    }

    fn add_tailscale(&self, all: &mut Vec<SocketAddr>, settings: &Settings, device: &Device) {
        if let Some(peer) = self.on_tailscale(device, settings) {
            let address = SocketAddr::from((peer.address, PORT));
            if !all.contains(&address) {
                all.push(address);
            }
        }
    }

    /// Every place where a device may be, for one that has just been lost. It can have left this
    /// network before discovery notices.
    pub(super) fn anywhere(&self, settings: &Settings, device: &Device) -> Vec<SocketAddr> {
        let mut all = self.addresses(settings, device);
        self.add_tailscale(&mut all, settings, device);
        all
    }

    /// How the current connection runs, if that is over Tailscale.
    pub fn route(&self) -> Option<Route> {
        let at = self.viewing.as_ref()?.at?;
        let mut peers = self.away.peers.iter();
        peers.find(|peer| IpAddr::V4(peer.address) == at)?.route
    }

    /// Devices in Tailscale that could be paired.
    pub fn strangers(&self, settings: &Settings) -> Vec<Peer> {
        let is_known = |peer: &&Peer| {
            self.found.iter().any(|found| {
                let ips = found.addresses.iter().map(SocketAddr::ip);
                ips.into_iter().any(|ip| ip == IpAddr::V4(peer.address))
            }) || self.devices.iter().any(|device| {
                self.on_tailscale(device, settings)
                    .is_some_and(|paired| paired == *peer)
            })
        };
        let peers = self.away.peers.iter();
        peers
            .filter(|peer| peer.online && peer.is_windows && !is_known(peer))
            .cloned()
            .collect()
    }

    pub(super) fn read_wakeable(&mut self) {
        if let Some(node) = &self.node {
            let told = |id: &DeviceId| node.store().sleeper(*id).is_some();
            self.away.wakeable = self.devices.iter().map(|d| d.id).filter(told).collect();
        }
    }
}

impl Backend {
    pub fn wake(&self, device: &Device) {
        let mut state = self.state();
        let start = Instant::now();
        state.away.waking = Some((device.id, start));
        state.message = None;
        let task = self.shared.clone().wake(device.clone(), start);
        self.runtime.spawn(task);
    }

    pub fn stop_waking(&self) {
        self.state().away.waking = None;
    }
}

impl Shared {
    /// Exchanges with a paired device how to wake each other.
    pub(super) fn greet(self: &Arc<Self>, id: DeviceId, addresses: Vec<SocketAddr>) {
        let Some(node) = lock(&self.state).node.clone() else {
            return;
        };
        let shared = self.clone();
        tokio::spawn(async move {
            if node.greet(&addresses, id).await.is_ok() {
                shared.update(State::read_wakeable);
            }
        });
    }

    async fn wake(self: Arc<Self>, device: Device, start: Instant) {
        let result = self.try_to_wake(&device, start).await;
        self.update(|state| {
            // Otherwise the user has given up on it.
            if state.away.waking != Some((device.id, start)) {
                return;
            }
            state.away.waking = None;
            match result {
                Ok(()) => state.tell(format!("{} is awake.", device.name)),
                Err(reason) => state.fail(reason),
            }
        });
    }

    async fn try_to_wake(&self, device: &Device, start: Instant) -> Result<(), String> {
        let name = &device.name;
        let known = lock(&self.settings)
            .addresses
            .get(&device.id.to_string())
            .cloned()
            .unwrap_or_default();
        let mut sent: Option<Instant> = None;
        while start.elapsed() < WAKE_LIMIT {
            let node = {
                let state = lock(&self.state);
                if state.away.waking != Some((device.id, start)) {
                    return Ok(());
                }
                if state.found.iter().any(|f| f.device.id == device.id) {
                    return Ok(());
                }
                state.node.clone()
            };
            if let Some(node) = node {
                if sent.is_none_or(|at| at.elapsed() >= WAKE_AGAIN) {
                    let problem = send_packets(&node, device.id).await.err();
                    if let Some(problem) = problem.filter(|_| sent.is_none()) {
                        return Err(format!("Could not wake {name}: {problem}."));
                    }
                    sent = Some(Instant::now());
                }
                // Discovery can take long to notice it.
                let answer = timeout(ANSWER_LIMIT, node.greet(&known, device.id));
                if matches!(answer.await, Ok(Ok(()))) {
                    lock(&self.state).away.awake.push(device.id);
                    return Ok(());
                }
            }
            sleep(Duration::from_secs(1)).await;
        }
        Err(format!(
            "{name} did not appear. It needs a network cable, and Wake-on-LAN turned on in its \
             BIOS and in Windows. Tether must also start there."
        ))
    }

    /// Asks Tailscale now and then, but only while someone may be looking.
    pub(super) async fn watch_tailscale(self: Arc<Self>) {
        let mut asked: Option<Instant> = None;
        loop {
            let hurry = tokio::select! {
                () = sleep(LOOK_INTERVAL) => false,
                () = self.ask_tailscale.notified() => true,
            };
            let is_due = asked.is_none_or(|at| at.elapsed() >= TAILSCALE_INTERVAL);
            let is_lost = || {
                let state = lock(&self.state);
                state.viewing.as_ref().is_some_and(|v| !v.connected)
            };
            if !(hurry || is_due && (system::window_is_visible() || is_lost())) {
                continue;
            }
            asked = Some(Instant::now());
            // Without it there is nothing to find or to lose.
            if !tailscale::is_installed() && lock(&self.state).away.peers.is_empty() {
                continue;
            }
            let Ok(peers) = tokio::task::spawn_blocking(tailscale::peers).await else {
                return;
            };
            if lock(&self.state).away.peers != peers {
                self.update(|state| state.away.peers = peers);
                self.tell_viewer_where();
            }
        }
    }
}

async fn send_packets(node: &Node, id: DeviceId) -> Result<(), String> {
    let sleeper = node
        .store()
        .sleeper(id)
        .ok_or("it has not told how to do that yet")?;
    tokio::task::spawn_blocking(move || sleeper.wake())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| "this device has no network that leads to it".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_read_from_the_viewers_words() {
        let ip = |line| connected_to(line).map(|ip| ip.to_string());
        assert_eq!(
            ip("Connected to PC at home at 100.64.0.2:48710").as_deref(),
            Some("100.64.0.2")
        );
        for line in ["Connected to PC", "Connected to PC at home", "Connecting"] {
            assert_eq!(ip(line), None);
        }
    }

    #[test]
    fn a_paired_device_is_reached_through_tailscale_only_if_it_is_not_near() {
        let peer = |name: &str, last, online| {
            Peer::sample(
                name,
                [100, 64, 0, last].into(),
                online,
                Some(Route::Relayed),
            )
        };
        let device = |name: &str, id: &str| Device {
            id: id.repeat(32).parse().unwrap(),
            name: name.into(),
        };
        let (pc, laptop) = (device("PC", "ab"), device("LAPTOP", "cd"));
        let mut state = State {
            devices: vec![pc.clone(), laptop.clone()],
            ..State::default()
        };
        state.away.peers = vec![
            peer("new", 4, true),
            peer("pc", 2, true),
            peer("laptop", 3, false),
        ];
        let mut settings = Settings::default();
        let old = SocketAddr::from(([192, 0, 2, 1], PORT));
        settings.addresses.insert(pc.id.to_string(), vec![old]);
        let far = SocketAddr::from(([100, 64, 0, 2], PORT));
        assert_eq!(state.addresses(&settings, &pc), [old, far]);
        assert!(state.addresses(&settings, &laptop).is_empty());
        let strangers = state.strangers(&settings);
        assert_eq!(strangers.len(), 1);
        assert_eq!(strangers[0].name, "new");

        let near = SocketAddr::from(([192, 0, 2, 7], PORT));
        state.found.push(net::discovery::Found {
            device: pc.clone(),
            kind: None,
            version: None,
            addresses: vec![near],
        });
        assert_eq!(state.addresses(&settings, &pc), [near]);
        assert_eq!(state.anywhere(&settings, &pc), [near, far]);
        assert_eq!(state.route(), None);
    }
}
