//! Finds, pairs and connects two machines from the command line. Run with no arguments for help.

use net::discovery::{Change, Discovery, Found};
use net::{Event, Node, PORT, Store};
use std::error::Error;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::time::timeout;

const HELP: &str = "\
On one machine:   devices host               shows a PIN and waits
On the other:     devices list               lists devices on this network
                  devices pair PIN [IP]      pairs with the first device found, or with IP
                  devices connect [IP]       connects to a paired device and measures the delay

Keys and paired devices are kept in %LOCALAPPDATA%\\Tether, or in TETHER_FOLDER if set.";

const SEARCH: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    let store = Store::open(match std::env::var("TETHER_FOLDER") {
        Ok(folder) => folder,
        Err(_) => format!("{}\\Tether", std::env::var("LOCALAPPDATA")?),
    })?;
    let anywhere = |port: u16| SocketAddr::from(([0, 0, 0, 0], port));

    match arguments[..] {
        ["host"] => {
            let (node, mut events) = Node::bind(anywhere(PORT), &name, store)?;
            let _announced = Discovery::start(node.id(), &name, PORT)?;
            println!(
                "{name} is visible on this network. PIN: {}",
                node.show_pin()?
            );
            println!("The PIN works once, for two minutes. Press Ctrl+C to stop.");
            while let Some(event) = events.recv().await {
                match event {
                    Event::Paired(device) => println!("Paired with {}", device.name),
                    Event::PairingFailed(error) => println!("Pairing failed: {error}"),
                    Event::Connected(session) => {
                        println!(
                            "{} connected from {}",
                            session.device.name,
                            session.connection.remote_address()
                        );
                        tokio::spawn(async move {
                            session.connection.closed().await;
                            println!("{} disconnected", session.device.name);
                        });
                    }
                }
            }
        }
        ["list"] => {
            let (node, _events) = Node::bind(anywhere(0), &name, store)?;
            for found in search(&node, &name).await? {
                let paired = node.store().find(found.device.id)?.is_some();
                println!(
                    "{}  {:?}  {}",
                    found.device.name,
                    found.addresses,
                    if paired { "paired" } else { "not paired" }
                );
            }
        }
        ["pair", pin, ref address @ ..] if address.len() <= 1 => {
            let (node, _events) = Node::bind(anywhere(0), &name, store)?;
            let (addresses, id) = match address {
                [ip] => (vec![(ip.parse::<std::net::IpAddr>()?, PORT).into()], None),
                _ => {
                    let found = search(&node, &name).await?;
                    let found = found.into_iter().next().ok_or("no device found")?;
                    (found.addresses, Some(found.device.id))
                }
            };
            let device = node.pair(&addresses, id, &pin.parse()?).await?;
            println!("Paired with {}", device.name);
            node.shut_down().await;
        }
        ["connect", ref address @ ..] if address.len() <= 1 => {
            let (node, _events) = Node::bind(anywhere(0), &name, store)?;
            let paired = node.store().devices()?;
            let (addresses, id) = match address {
                [ip] => {
                    let device = paired.last().ok_or("no paired device")?;
                    (
                        vec![(ip.parse::<std::net::IpAddr>()?, PORT).into()],
                        device.id,
                    )
                }
                _ => {
                    let found = search(&node, &name).await?;
                    let found = found
                        .into_iter()
                        .find(|f| paired.iter().any(|d| d.id == f.device.id))
                        .ok_or("no paired device found")?;
                    (found.addresses, found.device.id)
                }
            };
            let session = node.connect(&addresses, id).await?;
            println!(
                "Connected to {} at {}, round trip {:.2} ms",
                session.device.name,
                session.connection.remote_address(),
                session.connection.rtt().as_secs_f64() * 1e3
            );
            node.shut_down().await;
        }
        _ => println!("{HELP}"),
    }
    Ok(())
}

async fn search(node: &Node, name: &str) -> Result<Vec<Found>, Box<dyn Error>> {
    let mut discovery = Discovery::start(node.id(), name, node.address()?.port())?;
    let mut all: Vec<Found> = Vec::new();
    let _ = timeout(SEARCH, async {
        while let Some(change) = discovery.next().await {
            match change {
                Change::Found(found) => {
                    all.retain(|f| f.device.id != found.device.id);
                    all.push(found);
                }
                Change::Lost(id) => all.retain(|f| f.device.id != id),
            }
        }
    })
    .await;
    Ok(all)
}
