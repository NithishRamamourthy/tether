//! Finds devices through Tailscale, if the user has installed it.
//!
//! We only ever ask it for its status. What it says is a hint about where to connect: trust
//! still comes from pairing and the certificate check.

use serde_json::Value;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const LIMIT: Duration = Duration::from_secs(4);
/// Far more than a thousand devices need.
const MAX_OUTPUT: u64 = 8 << 20;
const MAX_PEERS: usize = 1000;
const MAX_NAME: usize = 40;
/// Windows cuts the names that Tether uses to this length, but not those that Tailscale uses.
const SHORT_NAME: usize = 15;

/// How packets reach a device that is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Direct,
    /// Through a server of Tailscale, or another device.
    Relayed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub name: String,
    /// What it is called in Tailscale, which the user can change.
    label: String,
    pub address: Ipv4Addr,
    pub online: bool,
    pub is_windows: bool,
    /// `None` while nothing is being sent.
    pub route: Option<Route>,
}

/// Whether an address belongs to Tailscale.
pub fn is_address(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if u32::from(ip) >> 22 == u32::from(Ipv4Addr::new(100, 64, 0, 0)) >> 22)
}

fn program() -> Option<PathBuf> {
    let folder = std::env::var_os("ProgramFiles")?;
    let program = PathBuf::from(folder).join(r"Tailscale\tailscale.exe");
    program.is_file().then_some(program)
}

pub fn is_installed() -> bool {
    program().is_some()
}

/// The other devices of the user's Tailscale network. Empty without Tailscale, or if anything
/// goes wrong. Takes a moment.
pub fn peers() -> Vec<Peer> {
    let ask = || {
        let mut child = Command::new(program()?)
            .args(["status", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .ok()?;
        let (tell, told) = channel();
        if let Some(output) = child.stdout.take() {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let read = output.take(MAX_OUTPUT).read_to_end(&mut bytes);
                tell.send(read.map(|_| bytes))
            });
        }
        let bytes = told.recv_timeout(LIMIT);
        // It has nothing more to say, or takes too long.
        let _ = child.kill();
        let _ = child.wait();
        parse(&bytes.ok()?.ok()?)
    };
    ask().unwrap_or_default()
}

/// Skips each device that makes no sense.
fn parse(json: &[u8]) -> Option<Vec<Peer>> {
    let status: Value = serde_json::from_slice(json).ok()?;
    // While signed out or stopped, it still lists what it remembers.
    if status.get("BackendState")?.as_str()? != "Running" {
        return None;
    }
    let peers = status.get("Peer")?.as_object()?;
    let mut all: Vec<_> = peers.values().filter_map(peer).take(MAX_PEERS).collect();
    all.sort_by(|a, b| (&a.name, a.address).cmp(&(&b.name, b.address)));
    Some(all)
}

fn peer(value: &Value) -> Option<Peer> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default();
    let is = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    let address = value
        .get("TailscaleIPs")?
        .as_array()?
        .iter()
        .filter_map(|ip| ip.as_str()?.parse().ok())
        .find(|&ip| is_address(IpAddr::V4(ip)))?;
    let clean = |name: &str| -> String {
        let shown = name.chars().filter(|c| c.is_ascii_graphic() || *c == ' ');
        shown.take(MAX_NAME).collect()
    };
    let label = clean(text("DNSName").split('.').next().unwrap_or_default());
    let name = Some(clean(text("HostName"))).filter(|name| !name.trim().is_empty());
    let name = name.unwrap_or_else(|| label.clone());
    let route = if !text("PeerRelay").is_empty() {
        Some(Route::Relayed)
    } else if !text("CurAddr").is_empty() {
        Some(Route::Direct)
    } else {
        is("Active").then_some(Route::Relayed)
    };
    (!name.is_empty()).then_some(Peer {
        name,
        label,
        address,
        online: is("Online"),
        is_windows: text("OS").eq_ignore_ascii_case("windows"),
        route,
    })
}

impl Peer {
    #[cfg(test)]
    pub fn sample(name: &str, address: Ipv4Addr, online: bool, route: Option<Route>) -> Self {
        Self {
            name: name.into(),
            label: String::new(),
            address,
            online,
            is_windows: true,
            route,
        }
    }

    fn is_called(&self, name: &str) -> bool {
        let short = |full: &str| {
            name.len() == SHORT_NAME
                && full
                    .get(..SHORT_NAME)
                    .is_some_and(|start| start.eq_ignore_ascii_case(name))
        };
        [&self.name, &self.label]
            .into_iter()
            .any(|full| full.eq_ignore_ascii_case(name) || short(full))
    }
}

/// The peer that is a paired device: by an address where it was before, or else by its name.
pub fn find<'a>(peers: &'a [Peer], name: &str, known: &[SocketAddr]) -> Option<&'a Peer> {
    let by_address = peers
        .iter()
        .find(|peer| known.iter().any(|a| a.ip() == IpAddr::V4(peer.address)));
    by_address.or_else(|| {
        let mut called = peers.iter().filter(|p| p.is_windows && p.is_called(name));
        // Old entries of the same machine stay in the list for a while.
        called.clone().find(|p| p.online).or_else(|| called.next())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "Version": "1.90.0", "BackendState": "Running",
        "Self": {"HostName": "EXAMPLE-LAPTOP", "TailscaleIPs": ["100.64.0.1"]},
        "Peer": {
            "nodekey:a": {"HostName": "EXAMPLE-PC", "DNSName": "example-pc.example.ts.net.",
                "OS": "windows", "TailscaleIPs": ["fd7a:115c:a1e0::2", "100.64.0.2"],
                "CurAddr": "192.0.2.1:41641", "Relay": "syd", "Online": true, "Active": true},
            "nodekey:b": {"HostName": "relayed", "DNSName": "renamed.example.ts.net.",
                "OS": "windows", "TailscaleIPs": ["100.64.0.3"],
                "CurAddr": "", "Relay": "syd", "Online": true, "Active": true},
            "nodekey:c": {"HostName": "phone", "OS": "android", "TailscaleIPs": ["100.64.0.4"],
                "CurAddr": "", "Relay": "syd", "Online": false, "Active": false},
            "nodekey:d": {"HostName": "over-a-peer", "OS": "linux", "TailscaleIPs": ["100.64.0.5"],
                "CurAddr": "", "PeerRelay": "192.0.2.9:1:vni:2", "Online": true, "Active": true}
        }}"#;

    #[test]
    fn devices_and_their_routes_are_read() {
        let peers = parse(SAMPLE.as_bytes()).unwrap();
        let seen: Vec<_> = peers
            .iter()
            .map(|p| (p.name.as_str(), p.address.octets()[3], p.online, p.route))
            .collect();
        assert_eq!(
            seen,
            [
                ("EXAMPLE-PC", 2, true, Some(Route::Direct)),
                ("over-a-peer", 5, true, Some(Route::Relayed)),
                ("phone", 4, false, None),
                ("relayed", 3, true, Some(Route::Relayed)),
            ]
        );
    }

    #[test]
    fn paired_devices_are_found_by_address_and_by_name() {
        let peers = parse(SAMPLE.as_bytes()).unwrap();
        let at = |name: &str, known: &[SocketAddr]| {
            find(&peers, name, known).map(|p| p.address.octets()[3])
        };
        assert_eq!(at("example-pc", &[]), Some(2));
        assert_eq!(at("RENAMED", &[]), Some(3));
        // Not a Windows machine, so it cannot be ours.
        assert_eq!(at("phone", &[]), None);
        assert_eq!(at("example", &[]), None);
        let moved = [SocketAddr::from(([100, 64, 0, 3], 48710))];
        assert_eq!(at("EXAMPLE-PC", &moved), Some(3));
        assert_eq!(at("", &[]), None);
    }

    #[test]
    fn names_that_windows_has_shortened_still_match() {
        let json = SAMPLE.replace("EXAMPLE-PC", "example-pc-with-a-long-name");
        let peers = parse(json.as_bytes()).unwrap();
        assert!(find(&peers, "EXAMPLE-PC-WITH", &[]).is_some());
        assert!(find(&peers, "EXAMPLE-PC-WIT", &[]).is_none());
    }

    #[test]
    fn nonsense_gives_nothing() {
        for json in [
            "",
            "null",
            "[]",
            "{\"BackendState\": 5}",
            "{\"BackendState\": \"Running\", \"Peer\": null}",
        ] {
            assert_eq!(parse(json.as_bytes()), None, "{json}");
        }
        assert_eq!(parse(SAMPLE.replace("Running", "Stopped").as_bytes()), None);
        // An address outside Tailscale's range must not become a place to connect to.
        let odd = r#"{"BackendState": "Running", "Peer": {
            "a": 7, "b": {}, "c": {"HostName": "x", "TailscaleIPs": "100.64.0.1"},
            "d": {"HostName": "x", "TailscaleIPs": ["192.0.2.1", 5, "text"]},
            "e": {"HostName": ["x"], "TailscaleIPs": ["100.64.0.1"]},
            "f": {"HostName": "a\nb\u202ec", "Online": "yes", "TailscaleIPs": ["100.64.0.6"]}}}"#;
        let peers = parse(odd.as_bytes()).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!((peers[0].name.as_str(), peers[0].online), ("abc", false));
    }

    #[test]
    fn only_its_own_addresses_belong_to_tailscale() {
        for (ip, expected) in [
            ([100, 64, 0, 0], true),
            ([100, 127, 255, 255], true),
            ([100, 128, 0, 0], false),
            ([100, 63, 0, 1], false),
            ([192, 168, 1, 1], false),
        ] {
            assert_eq!(is_address(IpAddr::from(ip)), expected);
        }
    }
}
