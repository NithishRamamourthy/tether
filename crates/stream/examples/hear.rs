//! Pretends to be a host, and prints the input that a viewer sends instead of applying it.
//!
//! For testing a viewer without anything happening to this machine. It shows no picture, and
//! pairs only with whoever types its PIN.
//! `cargo run -p stream --example hear -- FOLDER PORT`

use net::media::{self, Role};
use net::{Event, Node, Session, Store, control};
use proto::packet::Kind;
use proto::wire::{Control, CursorState, InputPacket, Report, Status};
use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use stream::{clock, order::Inbox};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().ok_or("the folder is missing")?;
    let port = args.next().ok_or("the port is missing")?.parse()?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let (node, mut events) = Node::bind(
        address,
        "Stand-in",
        Store::open(std::path::Path::new(&folder))?,
    )?;
    println!("PIN {}", node.show_pin()?);
    while let Some(event) = events.recv().await {
        match event {
            Event::Connected(session) => {
                println!("connected");
                if let Err(error) = hear(session).await {
                    println!("{error}");
                }
                println!("gone");
            }
            Event::Paired(device) => println!("paired with {}", device.name),
            Event::PairingFailed(error) => println!("not paired: {error}"),
        }
    }
    Ok(())
}

async fn hear(mut session: Session) -> Result<(), Box<dyn Error>> {
    let first = control::receive(&mut session.control.1).await?;
    println!("{first:?}");
    let (sender, mut receiver) = media::open(&session, Role::Host, None)?;
    let port = sender.port()?;
    control::send(&mut session.control.0, &Control::Started { port }).await?;
    receiver.set_timeout(std::time::Duration::from_millis(100))?;
    let connection = session.connection.clone();
    tokio::task::spawn_blocking(move || {
        let (mut inbox, mut echo) = (Inbox::default(), 0);
        while connection.close_reason().is_none() {
            let Ok(Some(packet)) = receiver.receive() else {
                continue;
            };
            match packet.kind {
                Kind::Report => echo = Report::parse(packet.payload).map_or(echo, |r| r.time),
                Kind::Input => {
                    if let Ok(packet) = InputPacket::parse(packet.payload) {
                        for event in inbox.accept(&packet) {
                            println!("{event:?}");
                        }
                    }
                }
                _ => {}
            }
            let status = Status {
                echo,
                echo_age: 0,
                time: clock::now(),
                last_frame: 0,
                next_input: inbox.next,
                cursor: CursorState::default(),
            };
            let mut payload = Vec::new();
            status.write(&mut payload);
            let _ = sender.send(Kind::Status, &payload);
        }
    })
    .await?;
    Ok(())
}
