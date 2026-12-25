//! Finds out why a paired device cannot be reached.

use super::{Backend, Shared, lock};
use crate::tailscale;
use net::{Device, DeviceId};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use windows::Win32::NetworkManagement::IpHelper::SendARP;

const ANSWER_LIMIT: Duration = Duration::from_secs(5);
const LOOK_LIMIT: Duration = Duration::from_secs(8);

pub struct Why {
    pub id: DeviceId,
    /// `None` while the check is running.
    pub found: Option<Findings>,
}

#[derive(Debug, PartialEq)]
pub struct Findings {
    /// What was checked, and whether it is as it should be.
    pub checks: Vec<(bool, String)>,
    pub advice: String,
}

/// Whether something is at the addresses where the device was last.
#[derive(Clone, Copy, Debug, PartialEq)]
enum There {
    Something,
    Nothing,
    /// They belong to another network than ours.
    Elsewhere,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Fine,
    /// It does not know us any more.
    Stranger,
    /// Another device has its address now.
    SomeoneElse,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tail {
    /// Tailscale is not here, or does not know the device.
    No,
    Offline,
    Online,
}

struct Facts {
    network: bool,
    there: There,
    answer: Answer,
    tail: Tail,
    can_wake: bool,
}

fn explain(name: &str, this: &str, facts: &Facts) -> Findings {
    let mut checks = vec![if facts.network {
        (true, format!("This {this} is on a network."))
    } else {
        (false, format!("This {this} is not on any network."))
    }];
    if facts.network && facts.answer != Answer::Fine {
        checks.push(match facts.there {
            There::Something => (true, "A device is at its last address.".into()),
            There::Nothing => (false, "Nothing is at its last address.".into()),
            There::Elsewhere => (false, "It was last seen on another network.".into()),
        });
    }
    if facts.network {
        checks.push(match facts.answer {
            Answer::Fine => (true, "Tether answers there.".into()),
            Answer::Stranger => (false, format!("It no longer knows this {this}.")),
            Answer::SomeoneElse => (false, "Another device has its last address now.".into()),
            Answer::None => (false, "Tether does not answer there.".into()),
        });
        match facts.tail {
            Tail::No => {}
            Tail::Offline => checks.push((false, "It is offline in Tailscale.".into())),
            Tail::Online => checks.push((true, "It is online in Tailscale.".into())),
        }
    }
    let wake = if facts.can_wake {
        " If it is asleep, try Wake."
    } else {
        ""
    };
    let start = format!(
        "On {name}, open Tether and turn on \"Allow connections\". If it is on, let Tether through \
         the firewall there, for private and public networks."
    );
    let advice = match facts {
        Facts { network: false, .. } => format!("Connect this {this} to Wi-Fi or a cable first."),
        Facts {
            answer: Answer::Fine,
            ..
        } => "You can connect now.".into(),
        Facts {
            answer: Answer::Stranger,
            ..
        } => format!("Remove {name} below, then pair the two again."),
        Facts {
            answer: Answer::SomeoneElse,
            ..
        } => format!("Open Tether on {name}. Its new address is then found by itself.{wake}"),
        Facts {
            tail: Tail::Online, ..
        }
        | Facts {
            there: There::Something,
            ..
        } => start,
        Facts {
            there: There::Nothing,
            ..
        } => format!("{name} is probably off or asleep, or on another network.{wake}"),
        Facts {
            there: There::Elsewhere,
            ..
        } => format!(
            "Connect both to the same network. From elsewhere, both need Tailscale, signed in to \
             the same account.{wake}"
        ),
    };
    Findings { checks, advice }
}

/// Whether there is a way out of this device. Sends nothing.
fn has_network() -> bool {
    UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|socket| socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)))
        .is_ok()
}

/// Asks the local network who has this address. Even a machine whose firewall blocks everything
/// has to answer that.
fn look_at(address: Ipv4Addr) -> There {
    const BAD_NET_NAME: u32 = 67;
    let mut mac = [0u8; 8];
    let mut len = mac.len() as u32;
    // SAFETY: the buffer has the stated size.
    let code = unsafe {
        SendARP(
            u32::from_ne_bytes(address.octets()),
            0,
            mac.as_mut_ptr().cast(),
            &mut len,
        )
    };
    match code {
        0 if len > 0 => There::Something,
        BAD_NET_NAME => There::Elsewhere,
        _ => There::Nothing,
    }
}

fn look(addresses: Vec<Ipv4Addr>) -> There {
    let threads: Vec<_> = addresses
        .into_iter()
        .map(|address| std::thread::spawn(move || look_at(address)))
        .collect();
    let all: Vec<_> = threads.into_iter().filter_map(|t| t.join().ok()).collect();
    [There::Something, There::Nothing]
        .into_iter()
        .find(|there| all.contains(there))
        .unwrap_or(There::Elsewhere)
}

/// Those that say something about the local network. Virtual networks have the same addresses on
/// many machines, so one that is ours too says nothing.
fn local(addresses: &[SocketAddr]) -> Vec<Ipv4Addr> {
    let is_ours = |ip: Ipv4Addr| UdpSocket::bind((ip, 0)).is_ok();
    addresses
        .iter()
        .filter_map(|address| match address.ip() {
            IpAddr::V4(ip) if !tailscale::is_address(ip.into()) && !is_ours(ip) => Some(ip),
            _ => None,
        })
        .collect()
}

impl Backend {
    pub fn ask_why(&self, device: &Device, this: &'static str) {
        self.state().why = Some(Why {
            id: device.id,
            found: None,
        });
        self.shared.ask_tailscale.notify_one();
        let (shared, device) = (self.shared.clone(), device.clone());
        self.runtime.spawn(async move {
            let found = shared.find_out(&device, this).await;
            shared.update(|state| {
                // Otherwise the user has closed it, or asks about another one.
                if let Some(why) = state.why.as_mut().filter(|why| why.id == device.id) {
                    why.found = Some(found);
                }
            });
        });
    }
}

impl Shared {
    async fn find_out(self: &Arc<Self>, device: &Device, this: &str) -> Findings {
        let settings = lock(&self.settings).clone();
        let (node, addresses, can_wake) = {
            let state = lock(&self.state);
            (
                state.node.clone(),
                state.addresses(&settings, device),
                state.away.wakeable.contains(&device.id),
            )
        };
        let places = local(&addresses);
        let looking = tokio::task::spawn_blocking(move || look(places));
        let answer = async {
            let Some(node) = node.filter(|_| !addresses.is_empty()) else {
                return Answer::None;
            };
            match timeout(ANSWER_LIMIT, node.greet(&addresses, device.id)).await {
                Ok(Ok(())) => Answer::Fine,
                Ok(Err(net::Error::NotPaired)) => Answer::Stranger,
                Ok(Err(net::Error::WrongDevice)) => Answer::SomeoneElse,
                _ => Answer::None,
            }
        };
        let (answer, there) = tokio::join!(answer, timeout(LOOK_LIMIT, looking));
        if answer == Answer::Fine {
            self.update(|state| {
                if !state.away.awake.contains(&device.id) {
                    state.away.awake.push(device.id);
                }
            });
        }
        // By now, Tailscale has been asked again.
        let tail = {
            let state = lock(&self.state);
            let known = settings.addresses.get(&device.id.to_string());
            let known = known.map_or(&[][..], Vec::as_slice);
            match tailscale::find(&state.away.peers, &device.name, known) {
                None => Tail::No,
                Some(peer) if peer.online => Tail::Online,
                Some(_) => Tail::Offline,
            }
        };
        let facts = Facts {
            network: has_network(),
            there: match there {
                Ok(Ok(there)) => there,
                _ => There::Nothing,
            },
            answer,
            tail,
            can_wake,
        };
        explain(&settings.name(device), this, &facts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            network: true,
            there: There::Nothing,
            answer: Answer::None,
            tail: Tail::No,
            can_wake: false,
        }
    }

    fn advice(facts: Facts) -> String {
        explain("PC", "laptop", &facts).advice
    }

    #[test]
    fn the_advice_fits_what_was_found() {
        let off = explain("PC", "laptop", &facts());
        assert_eq!(off.checks.iter().filter(|(good, _)| *good).count(), 1);
        assert!(off.advice.contains("off or asleep") && !off.advice.contains("Wake"));
        let can_wake = true;
        assert!(
            advice(Facts {
                can_wake,
                ..facts()
            })
            .contains("try Wake")
        );
        for blocked in [
            Facts {
                there: There::Something,
                ..facts()
            },
            Facts {
                there: There::Elsewhere,
                tail: Tail::Online,
                ..facts()
            },
        ] {
            assert!(advice(blocked).contains("firewall"));
        }
        let there = There::Elsewhere;
        assert!(advice(Facts { there, ..facts() }).contains("Tailscale"));
        let answer = Answer::Stranger;
        assert!(advice(Facts { answer, ..facts() }).contains("pair the two again"));
        let answer = Answer::Fine;
        let fine = explain("PC", "laptop", &Facts { answer, ..facts() });
        assert!(fine.checks.iter().all(|(good, _)| *good));
        let network = false;
        let none = explain("PC", "laptop", &Facts { network, ..facts() });
        assert_eq!(none.checks.len(), 1);
    }

    #[test]
    fn foreign_networks_and_own_addresses_say_nothing() {
        let own = SocketAddr::from(([127, 0, 0, 1], 5));
        let tail = SocketAddr::from(([100, 64, 0, 2], 5));
        let near = SocketAddr::from(([192, 0, 2, 7], 5));
        assert_eq!(local(&[own, tail, near]), [Ipv4Addr::new(192, 0, 2, 7)]);
        assert_eq!(look(Vec::new()), There::Elsewhere);
        assert_eq!(look_at(Ipv4Addr::new(192, 0, 2, 7)), There::Elsewhere);
    }
}
