//! Wake-on-LAN: what a sleeping device needs to hear, and saying it.
//!
//! Two paired devices tell each other about their network adapters over an authenticated
//! connection. Later, a magic packet with an adapter's MAC address wakes the machine around it.

use crate::{DeviceId, Error, Result, Store};
#[cfg(windows)]
use cards::own;
use quinn::{RecvStream, SendStream};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::PoisonError;

const FILE: &str = "wake.bin";
const MAX_ADAPTERS: usize = 8;
/// By custom. The network card looks for the packet at any port.
const PORT: u16 = 9;

/// A network card, and the broadcast address of the network that it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Adapter {
    mac: [u8; 6],
    broadcast: Ipv4Addr,
}

/// What we know about waking a device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sleeper {
    adapters: Vec<Adapter>,
    /// Where it last proved to be itself.
    last: Option<Ipv4Addr>,
}

const ADAPTER_LEN: usize = 10;

fn encode(adapters: &[Adapter]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for adapter in adapters.iter().take(MAX_ADAPTERS) {
        bytes.extend(adapter.mac);
        bytes.extend(adapter.broadcast.octets());
    }
    bytes
}

fn parse(bytes: &[u8]) -> Result<Vec<Adapter>> {
    let (all, rest) = bytes.as_chunks::<ADAPTER_LEN>();
    if !rest.is_empty() || all.len() > MAX_ADAPTERS {
        return Err(Error::Protocol);
    }
    all.iter()
        .map(|&[a, b, c, d, e, f, w, x, y, z]| {
            let mac = [a, b, c, d, e, f];
            // The lowest bit marks a group, which no single card is.
            if mac == [0; 6] || a & 1 != 0 {
                return Err(Error::Protocol);
            }
            Ok(Adapter {
                mac,
                broadcast: Ipv4Addr::new(w, x, y, z),
            })
        })
        .collect()
}

pub(crate) async fn send(stream: &mut SendStream, adapters: &[Adapter]) -> Result<()> {
    let mut bytes = encode(adapters);
    bytes.insert(0, bytes.len() as u8);
    Ok(stream.write_all(&bytes).await?)
}

pub(crate) async fn receive(stream: &mut RecvStream) -> Result<Vec<Adapter>> {
    let mut len = [0];
    stream.read_exact(&mut len).await?;
    let mut bytes = vec![0; len[0].into()];
    stream.read_exact(&mut bytes).await?;
    parse(&bytes)
}

pub(crate) fn broadcast(address: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    let host_bits = u32::MAX.checked_shr(prefix.into()).unwrap_or(0);
    (u32::from(address) | host_bits).into()
}

#[cfg(windows)]
pub(crate) mod cards {
    use super::{Adapter, MAX_ADAPTERS, broadcast};
    use std::net::Ipv4Addr;
    use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    const ETHERNET: u32 = 6;
    const WIFI: u32 = 71;

    /// This machine's real network cards that are connected, and their own addresses.
    pub fn own() -> Vec<(Adapter, Ipv4Addr)> {
        // Without a gateway it is most likely the network of a virtual machine.
        let all = all().into_iter().filter(|card| card.has_gateway);
        let all = all.map(|card| {
            let adapter = Adapter {
                mac: card.mac,
                broadcast: broadcast(card.address, card.prefix),
            };
            (adapter, card.address)
        });
        all.take(MAX_ADAPTERS).collect()
    }

    pub struct Card {
        mac: [u8; 6],
        pub address: Ipv4Addr,
        /// How many bits of the address its network shares.
        pub prefix: u8,
        has_gateway: bool,
        pub is_cable: bool,
    }

    /// All that are connected, including those of virtual machines.
    pub fn all() -> Vec<Card> {
        let flags = GAA_FLAG_INCLUDE_GATEWAYS
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_DNS_SERVER
            | GAA_FLAG_SKIP_MULTICAST;
        let mut size = 32u32 << 10;
        let mut all = Vec::new();
        // The list can grow between two calls.
        for _ in 0..4 {
            // As `u64`, so that it is aligned for the structures.
            let mut buffer = vec![0u64; size.div_ceil(8) as usize];
            let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            // SAFETY: the buffer has the stated size. On success it holds a linked list, whose
            // pointers all lead into the buffer or are null.
            unsafe {
                match GetAdaptersAddresses(AF_INET.0.into(), flags, None, Some(first), &mut size) {
                    code if code == ERROR_SUCCESS.0 => {
                        let mut next = first.cast_const();
                        while let Some(adapter) = next.as_ref() {
                            all.extend(read(adapter));
                            next = adapter.Next;
                        }
                        break;
                    }
                    code if code == ERROR_BUFFER_OVERFLOW.0 => {}
                    _ => break,
                }
            }
        }
        all
    }

    /// # Safety
    /// The adapter must come from `GetAdaptersAddresses`, with its buffer still alive.
    unsafe fn read(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Option<Card> {
        if adapter.OperStatus != IfOperStatusUp
            || !matches!(adapter.IfType, ETHERNET | WIFI)
            || adapter.PhysicalAddressLength != 6
        {
            return None;
        }
        let mac = *adapter.PhysicalAddress.first_chunk()?;
        // SAFETY: as promised by the caller. We asked for IPv4 only, and check it again.
        let (address, prefix) = unsafe {
            let unicast = adapter.FirstUnicastAddress.as_ref()?;
            let socket = unicast.Address.lpSockaddr.as_ref()?;
            if socket.sa_family != AF_INET {
                return None;
            }
            let address = *unicast.Address.lpSockaddr.cast::<SOCKADDR_IN>();
            let address = u32::from_be(address.sin_addr.S_un.S_addr);
            (Ipv4Addr::from(address), unicast.OnLinkPrefixLength)
        };
        Some(Card {
            mac,
            address,
            prefix,
            has_gateway: !adapter.FirstGatewayAddress.is_null(),
            is_cable: adapter.IfType == ETHERNET,
        })
    }
}

/// The networks that this device is on, and its addresses there. Other systems do not tell apps
/// the MAC addresses, and nobody needs to wake a phone.
#[cfg(not(windows))]
fn own() -> Vec<(Adapter, Ipv4Addr)> {
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    let networks = all.into_iter().filter_map(|network| match network.addr {
        if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => Some((
            Adapter {
                mac: [0; 6],
                broadcast: broadcast(v4.ip, v4.prefixlen),
            },
            v4.ip,
        )),
        _ => None,
    });
    networks.take(MAX_ADAPTERS).collect()
}

pub(crate) fn own_adapters() -> Vec<Adapter> {
    let all = own().into_iter().map(|(adapter, _)| adapter);
    all.filter(|adapter| adapter.mac != [0; 6]).collect()
}

/// The IPv4 addresses at which others may reach this device, most likely ones first. The last one is
/// that in Tailscale, if it runs.
pub fn own_addresses() -> Vec<Ipv4Addr> {
    // Asks the system for a route. Nothing is sent.
    let towards = |target: [u8; 4]| -> Option<Ipv4Addr> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect((Ipv4Addr::from(target), PORT)).ok()?;
        match socket.local_addr().ok()? {
            SocketAddr::V4(address) => Some(*address.ip()),
            SocketAddr::V6(_) => None,
        }
    };
    let in_tailscale = |ip: &Ipv4Addr| ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
    let mut all: Vec<_> = towards([192, 0, 2, 1])
        .into_iter()
        .filter(|ip| !in_tailscale(ip))
        .collect();
    all.extend(own().into_iter().map(|(_, address)| address));
    all.extend(towards([100, 100, 100, 100]).filter(in_tailscale));
    let mut seen = Vec::new();
    all.retain(|ip| {
        let is_new = !ip.is_loopback() && !ip.is_unspecified() && !seen.contains(ip);
        seen.push(*ip);
        is_new
    });
    all
}

#[cfg(test)]
pub(crate) fn example() -> Vec<Adapter> {
    vec![Adapter {
        mac: [2, 0, 0, 0, 0, 1],
        broadcast: Ipv4Addr::new(192, 0, 2, 255),
    }]
}

fn magic_packet(mac: [u8; 6]) -> Vec<u8> {
    let mut packet = vec![0xff; 6];
    packet.extend(mac.repeat(16));
    packet
}

/// Which packet to send from where to where.
///
/// A broadcast goes only to a network that the sleeper has been on, so that strangers elsewhere
/// do not learn its MAC address. Its own word is never an address to send to.
fn plan(sleeper: &Sleeper, own: &[(Adapter, Ipv4Addr)]) -> Vec<(Ipv4Addr, SocketAddrV4, [u8; 6])> {
    let mut all = Vec::new();
    for target in &sleeper.adapters {
        for (adapter, address) in own {
            if adapter.broadcast == target.broadcast {
                let to = SocketAddrV4::new(adapter.broadcast, PORT);
                all.push((*address, to, target.mac));
            }
        }
        if let Some(last) = sleeper.last {
            let to = SocketAddrV4::new(last, PORT);
            all.push((Ipv4Addr::UNSPECIFIED, to, target.mac));
        }
    }
    all
}

impl Sleeper {
    /// Sends one round of packets. Nobody answers them, and one may get lost.
    pub fn wake(&self) -> Result<()> {
        let mut result = Err(Error::Unreachable);
        for (from, to, mac) in plan(self, &own()) {
            let sent = UdpSocket::bind((from, 0)).and_then(|socket| {
                socket.set_broadcast(true)?;
                socket.send_to(&magic_packet(mac), to)
            });
            // One adapter that works is enough.
            if sent.is_ok() {
                result = Ok(());
            }
        }
        result
    }

    fn to_line(&self, id: &str) -> String {
        let hex: String = encode(&self.adapters)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let last = self.last.unwrap_or(Ipv4Addr::UNSPECIFIED);
        format!("{id} {last} {hex}\n")
    }

    fn from_line(line: &str) -> Option<(String, Self)> {
        let mut words = line.split(' ');
        let (id, last, hex) = (words.next()?, words.next()?, words.next()?);
        let bytes: Vec<u8> = hex
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
            .collect::<Option<_>>()?;
        let sleeper = Self {
            adapters: parse(&bytes).ok()?,
            last: Some(last.parse().ok()?).filter(|last: &Ipv4Addr| !last.is_unspecified()),
        };
        Some((id.into(), sleeper))
    }
}

/// Kept beside the list of devices, and encrypted like it.
impl Store {
    /// A damaged file is the same as none, because everything in it is learned again.
    fn sleepers(&self) -> BTreeMap<String, Sleeper> {
        let bytes = self.read(FILE, "wake").ok().flatten().unwrap_or_default();
        let text = String::from_utf8(bytes).unwrap_or_default();
        text.lines().filter_map(Sleeper::from_line).collect()
    }

    /// How to wake a paired device. `None` if it has never told.
    pub fn sleeper(&self, id: DeviceId) -> Option<Sleeper> {
        self.sleepers()
            .remove(&id.to_string())
            .filter(|sleeper| !sleeper.adapters.is_empty())
    }

    pub(crate) fn learn(
        &self,
        id: DeviceId,
        adapters: Vec<Adapter>,
        last: SocketAddr,
    ) -> Result<()> {
        let last = match last {
            SocketAddr::V4(last) => Some(*last.ip()),
            SocketAddr::V6(_) => None,
        };
        self.change_sleepers(|all| {
            let sleeper = all.entry(id.to_string()).or_default();
            // While it has no network card in use, what it said before still holds.
            if !adapters.is_empty() {
                sleeper.adapters = adapters;
            }
            sleeper.last = last.or(sleeper.last);
        })
    }

    pub(crate) fn forget_sleeper(&self, id: DeviceId) -> Result<()> {
        self.change_sleepers(|all| {
            all.remove(&id.to_string());
        })
    }

    fn change_sleepers(&self, edit: impl FnOnce(&mut BTreeMap<String, Sleeper>)) -> Result<()> {
        let _guard = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.sleepers();
        let mut all = before.clone();
        edit(&mut all);
        if all == before {
            return Ok(());
        }
        let text: String = all.iter().map(|(id, s)| s.to_line(id)).collect();
        self.write(FILE, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const HOME: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 255);
    const CAFE: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 255);

    fn adapter(last: u8, broadcast: Ipv4Addr) -> Adapter {
        Adapter {
            mac: [2, 0, 0, 0, 0, last],
            broadcast,
        }
    }

    #[test]
    fn the_magic_packet_has_the_standard_form() {
        let packet = magic_packet([1, 2, 3, 4, 5, 6]);
        assert_eq!(packet.len(), 102);
        assert_eq!(packet[..6], [0xff; 6]);
        assert!(packet[6..].chunks(6).all(|mac| mac == [1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn broadcast_addresses_follow_the_prefix() {
        let address = Ipv4Addr::new(172, 16, 5, 9);
        for (prefix, expected) in [
            (0, [255, 255, 255, 255]),
            (20, [172, 16, 15, 255]),
            (24, [172, 16, 5, 255]),
            (32, [172, 16, 5, 9]),
        ] {
            assert_eq!(broadcast(address, prefix), Ipv4Addr::from(expected));
        }
    }

    #[test]
    fn packets_only_go_where_the_device_was() {
        let me = Ipv4Addr::new(192, 168, 1, 7);
        let mut sleeper = Sleeper {
            adapters: vec![adapter(1, HOME), adapter(2, CAFE)],
            last: None,
        };
        let at_home = [(adapter(9, HOME), me)];
        let to = SocketAddrV4::new(HOME, 9);
        assert_eq!(plan(&sleeper, &at_home), [(me, to, [2, 0, 0, 0, 0, 1])]);
        let elsewhere = [(adapter(9, Ipv4Addr::new(10, 9, 9, 255)), me)];
        assert!(plan(&sleeper, &elsewhere).is_empty());
        sleeper.last = Some(Ipv4Addr::new(192, 168, 1, 5));
        let all = plan(&sleeper, &elsewhere);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|(_, to, _)| Some(*to.ip()) == sleeper.last));
    }

    #[test]
    fn hostile_adapters_are_refused() {
        let good = encode(&[adapter(1, HOME), adapter(2, CAFE)]);
        assert_eq!(parse(&good).unwrap().len(), 2);
        assert!(parse(&[]).unwrap().is_empty());
        assert!(parse(&good[1..]).is_err());
        assert!(parse(&[2; ADAPTER_LEN * (MAX_ADAPTERS + 1)]).is_err());
        assert!(parse(&[0; ADAPTER_LEN]).is_err());
        assert!(parse(&[0xff; ADAPTER_LEN]).is_err());
    }

    proptest! {
        #[test]
        fn no_input_panics(bytes in prop::collection::vec(any::<u8>(), 0..256), line in ".{0,80}") {
            let _ = parse(&bytes);
            let _ = Sleeper::from_line(&line);
        }
    }

    #[test]
    fn devices_are_remembered_until_they_are_forgotten() {
        let folder = std::env::temp_dir().join(format!("tether-wake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let store = Store::open(&folder).unwrap();
        let id: DeviceId = "ab".repeat(32).parse().unwrap();
        assert_eq!(store.sleeper(id), None);
        let known = vec![adapter(1, HOME)];
        let first = SocketAddr::from(([192, 168, 1, 5], 1));
        store.learn(id, known.clone(), first).unwrap();
        // It moved, and could not name an adapter.
        store
            .learn(id, vec![], SocketAddr::from(([192, 168, 1, 6], 2)))
            .unwrap();
        let expected = Sleeper {
            adapters: known,
            last: Some(Ipv4Addr::new(192, 168, 1, 6)),
        };
        assert_eq!(store.sleeper(id), Some(expected));
        store.remove(id).unwrap();
        assert_eq!(store.sleeper(id), None);
        std::fs::write(folder.join(FILE), b"nonsense").unwrap();
        assert_eq!(store.sleeper(id), None);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn own_adapters_can_be_sent() {
        let own = own_adapters();
        assert_eq!(parse(&encode(&own)).unwrap(), own);
    }
}
