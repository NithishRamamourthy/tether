//! Which addresses lead through a cable. That can be Ethernet, or a phone on USB that shares its
//! network with the PC ("USB tethering").

use crate::wake::broadcast;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

/// The head start of cables over Wi-Fi, which is slower but may answer first.
pub const HEAD_START: Duration = Duration::from_millis(150);

/// Those that lead through a cable, and the others.
pub fn sort(addresses: &[SocketAddr]) -> (Vec<SocketAddr>, Vec<SocketAddr>) {
    let cables = cables();
    addresses.iter().partition(|at| leads_through(at, &cables))
}

fn leads_through(at: &SocketAddr, cables: &[(Ipv4Addr, u8)]) -> bool {
    let IpAddr::V4(at) = at.ip() else {
        return false;
    };
    let mut cables = cables.iter();
    cables.any(|&(own, prefix)| at != own && broadcast(at, prefix) == broadcast(own, prefix))
}

/// This device's own addresses on cables, and how many bits of them the network shares.
#[cfg(windows)]
fn cables() -> Vec<(Ipv4Addr, u8)> {
    let all = crate::wake::cards::all().into_iter();
    let cables = all.filter(|card| card.is_cable);
    cables.map(|card| (card.address, card.prefix)).collect()
}

#[cfg(not(windows))]
fn cables() -> Vec<(Ipv4Addr, u8)> {
    let all = if_addrs::get_if_addrs().unwrap_or_default().into_iter();
    let cables = all.filter(|network| is_cable(&network.name));
    let addresses = cables.filter_map(|network| match network.addr {
        if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.prefixlen)),
        _ => None,
    });
    addresses.collect()
}

/// As Android names Ethernet, and USB with its several ways to share a network.
#[cfg(any(test, not(windows)))]
fn is_cable(name: &str) -> bool {
    ["eth", "usb", "rndis", "ncm"]
        .iter()
        .any(|kind| name.starts_with(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_neighbours_on_a_cable_get_a_head_start() {
        let cables = [(Ipv4Addr::new(192, 168, 42, 129), 24)];
        let leads = |ip: [u8; 4]| leads_through(&SocketAddr::from((ip, 48710)), &cables);
        assert!(leads([192, 168, 42, 7]));
        assert!(!leads([192, 168, 1, 7]));
        // This device itself is no neighbour.
        assert!(!leads([192, 168, 42, 129]));
        assert!(is_cable("rndis0") && is_cable("eth0") && is_cable("ncm0"));
        assert!(!is_cable("wlan0") && !is_cable("rmnet_data1") && !is_cable("tun0"));
    }
}
