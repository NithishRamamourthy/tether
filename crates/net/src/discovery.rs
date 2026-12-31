//! Finds other devices on the local network with mDNS.
//!
//! Anyone on the network can announce anything, so a [`Found`] device is only a hint about where
//! to connect. Trust comes from pairing and the certificate check.

use crate::identity::clean_name;
use crate::{Device, DeviceId, Result};
use mdns_sd::{Receiver, ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};

const SERVICE: &str = "_tether._udp.local.";
/// Bounds what a flood of fake announcements can fill.
const MAX_DEVICES: usize = 64;
/// Virtual machine and container networks add up: this laptop alone announces five.
const MAX_ADDRESSES: usize = 16;

/// What a device looks like, for a picture beside its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Laptop,
    Desktop,
    Phone,
    Tv,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Laptop => "laptop",
            Self::Desktop => "desktop",
            Self::Phone => "phone",
            Self::Tv => "tv",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        [Self::Laptop, Self::Desktop, Self::Phone, Self::Tv]
            .into_iter()
            .find(|kind| kind.word() == word)
    }
}

/// Which Tether a device has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u16; 3]);

impl Version {
    pub fn own() -> Option<Self> {
        Self::parse(env!("CARGO_PKG_VERSION"))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let version = [parts.next()?, parts.next()?, parts.next()?].map(str::parse);
        match (version, parts.next()) {
            ([Ok(a), Ok(b), Ok(c)], None) => Some(Self([a, b, c])),
            _ => None,
        }
    }

    pub fn is_newer(self) -> bool {
        Self::own().is_some_and(|own| self > own)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub device: Device,
    /// Older versions do not tell.
    pub kind: Option<Kind>,
    /// Unknown before 0.4.7.
    pub version: Option<Version>,
    pub addresses: Vec<SocketAddr>,
}

#[derive(Debug)]
pub enum Change {
    /// A device appeared, or its name or addresses changed.
    Found(Found),
    Lost(DeviceId),
}

/// Can announce this device, and watches for others until dropped.
pub struct Discovery {
    daemon: ServiceDaemon,
    events: Receiver<ServiceEvent>,
    own: DeviceId,
    /// Devices by their mDNS name, which is all we get when one leaves.
    known: HashMap<String, Found>,
}

impl Discovery {
    /// Without a port this device only watches, and nobody sees it.
    pub fn start(own: DeviceId, name: &str, port: Option<u16>) -> Result<Self> {
        Self::start_as(own, name, port, None)
    }

    /// Like `start`, and tells others what this device is.
    pub fn start_as(
        own: DeviceId,
        name: &str,
        port: Option<u16>,
        kind: Option<Kind>,
    ) -> Result<Self> {
        let daemon = ServiceDaemon::new()?;
        if let Some(port) = port {
            announce(&daemon, own, name, port, kind)?;
        }
        let events = daemon.browse(SERVICE)?;
        Ok(Self {
            daemon,
            events,
            own,
            known: HashMap::new(),
        })
    }

    /// Asks the network again at once. By itself, a search soon asks only once an hour and otherwise
    /// counts on devices that announce themselves, which Wi-Fi can lose.
    pub fn ask_again(&mut self) -> Result<()> {
        // What is known already comes once more, and `next` leaves that out.
        self.events = self.daemon.browse(SERVICE)?;
        Ok(())
    }

    /// Waits for the next change. Returns `None` if discovery has stopped.
    pub async fn next(&mut self) -> Option<Change> {
        loop {
            match self.events.recv_async().await.ok()? {
                ServiceEvent::ServiceResolved(service) => {
                    let Some(found) = read(&service).filter(|f| f.device.id != self.own) else {
                        continue;
                    };
                    let known = self.known.get(&service.fullname);
                    if known == Some(&found) || (known.is_none() && self.known.len() >= MAX_DEVICES)
                    {
                        continue;
                    }
                    self.known.insert(service.fullname, found.clone());
                    return Some(Change::Found(found));
                }
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    if let Some(found) = self.known.remove(&fullname) {
                        return Some(Change::Lost(found.device.id));
                    }
                }
                _ => {}
            }
        }
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        // Says goodbye, so that others see us leave at once. If it fails, they time us out.
        let _ = self.daemon.shutdown();
    }
}

fn announce(
    daemon: &ServiceDaemon,
    own: DeviceId,
    name: &str,
    port: u16,
    kind: Option<Kind>,
) -> Result<()> {
    let text = own.to_string();
    // The start of the id is unique enough, and unlike the name always valid here.
    let label = format!("tether-{}", &text[..16]);
    let host = format!("{label}.local.");
    let name = clean_name(name);
    let kind = kind.map_or("", Kind::word);
    let properties = [
        ("id", text.as_str()),
        ("name", name.as_str()),
        ("kind", kind),
        ("version", env!("CARGO_PKG_VERSION")),
    ];
    let service =
        ServiceInfo::new(SERVICE, &label, &host, "", port, &properties[..])?.enable_addr_auto();
    daemon.register(service)?;
    Ok(())
}

fn read(service: &ResolvedService) -> Option<Found> {
    let property = |key| service.get_properties().get_property_val_str(key);
    let found = found(
        property("id")?,
        property("name").unwrap_or_default(),
        service.get_addresses_v4(),
        service.port,
    )?;
    Some(Found {
        kind: property("kind").and_then(Kind::parse),
        version: property("version").and_then(Version::parse),
        ..found
    })
}

fn found(
    id: &str,
    name: &str,
    addresses: impl IntoIterator<Item = Ipv4Addr>,
    port: u16,
) -> Option<Found> {
    let mut addresses: Vec<SocketAddr> = addresses
        .into_iter()
        .filter(|a| {
            !(a.is_loopback() || a.is_unspecified() || a.is_multicast() || a.is_broadcast())
        })
        .map(|a| (a, port).into())
        .collect();
    addresses.sort();
    addresses.truncate(MAX_ADDRESSES);
    if addresses.is_empty() || port == 0 {
        return None;
    }
    Some(Found {
        device: Device {
            id: id.parse().ok()?,
            name: clean_name(name),
        },
        kind: None,
        version: None,
        addresses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;

    const LAN: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 5);

    fn id(byte: &str) -> DeviceId {
        byte.repeat(32).parse().unwrap()
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        let version = |text| Version::parse(text);
        assert!(version("0.10.0") > version("0.9.12"));
        assert_eq!(version("1.2.3").unwrap().to_string(), "1.2.3");
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.99999"] {
            assert_eq!(version(bad), None, "{bad}");
        }
        assert!(!Version::own().unwrap().is_newer());
        assert!(version("999.0.0").unwrap().is_newer());
    }

    #[test]
    fn announcements_are_checked() {
        let good = id("ab").to_string();
        let device = found(&good, "PC\n", [LAN, Ipv4Addr::LOCALHOST], 5).unwrap();
        assert_eq!(device.device.name, "PC");
        assert_eq!(device.addresses, [(LAN, 5).into()]);
        assert!(found("nonsense", "PC", [LAN], 5).is_none());
        assert!(found(&good, "PC", [LAN], 0).is_none());
        assert!(found(&good, "PC", [Ipv4Addr::LOCALHOST], 5).is_none());
        let many = (0..100).map(|n| Ipv4Addr::new(10, 0, 0, n));
        assert_eq!(
            found(&good, "", many, 5).unwrap().addresses.len(),
            MAX_ADDRESSES
        );
    }

    /// Uses the real network, where Windows may ask about the firewall.
    #[tokio::test]
    #[ignore = "sends multicast on the real network"]
    async fn two_devices_see_each_other_and_leave() {
        let mut pc = Discovery::start(id("a1"), "PC", Some(1001)).unwrap();
        let laptop = Discovery::start(id("b2"), "Laptop", Some(1002)).unwrap();
        let limit = Duration::from_secs(20);
        let seen = timeout(limit, async {
            loop {
                if let Some(Change::Found(found)) = pc.next().await
                    && found.device.id == id("b2")
                {
                    break found;
                }
            }
        })
        .await
        .expect("never found");
        assert_eq!(seen.device.name, "Laptop");
        assert_eq!(seen.addresses[0].port(), 1002);
        println!("found at {:?}", seen.addresses);
        // Asking again tells nothing twice, and forgets nobody.
        pc.ask_again().unwrap();
        let again = timeout(Duration::from_secs(3), pc.next()).await;
        assert!(again.is_err(), "told again: {again:?}");
        drop(laptop);
        timeout(limit, async {
            while !matches!(pc.next().await, Some(Change::Lost(lost)) if lost == id("b2")) {}
        })
        .await
        .expect("never noticed that it left");
    }
}
