//! Pretends to be a host, and prints the input that a viewer sends instead of applying it.
//!
//! For testing a viewer without anything happening to this machine. It pairs only with whoever
//! types its PIN. It shows no picture, unless it gets a file with one HEVC keyframe.
//! `cargo run -p stream --example hear -- FOLDER PORT [NAME [PICTURE.h265]]`

use net::media::{self, Role};
use net::{Event, Node, Session, Store, control};
use proto::fec::Splitter;
use proto::packet::Kind;
use proto::wire::{Control, CursorState, InputPacket, Report, Status, VideoCodec, VideoHeader};
use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use stream::{clock, order::Inbox};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().ok_or("the folder is missing")?;
    let port = args.next().ok_or("the port is missing")?.parse()?;
    let name = args.next().unwrap_or_else(|| "Stand-in".into());
    let picture: Option<Arc<[u8]>> = match args.next() {
        Some(path) => Some(std::fs::read(path)?.into()),
        None => None,
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let (node, mut events) =
        Node::bind(address, &name, Store::open(std::path::Path::new(&folder))?)?;
    println!("PIN {}", node.show_pin()?);
    while let Some(event) = events.recv().await {
        match event {
            Event::Panel(panel) => panel.refuse(),
            Event::Mouse(mouse) => mouse.refuse(),
            Event::Connected(session) => {
                println!("connected");
                if let Err(error) = hear(session, picture.clone()).await {
                    println!("{error}");
                }
                println!("gone");
            }
            Event::Paired(device) => println!("paired with {}", device.name),
            Event::PairingFailed(error) => println!("not paired: {error}"),
            Event::Handed(_) => {}
        }
    }
    Ok(())
}

async fn hear(mut session: Session, picture: Option<Arc<[u8]>>) -> Result<(), Box<dyn Error>> {
    let first = control::receive(&mut session.control.1).await?;
    println!("{first:?}");
    let (sender, mut receiver) = media::open(&session, Role::Host, None)?;
    let port = sender.port()?;
    control::send(&mut session.control.0, &Control::Started { port }).await?;
    receiver.set_timeout(std::time::Duration::from_millis(100))?;
    let connection = session.connection.clone();
    tokio::task::spawn_blocking(move || {
        let (mut inbox, mut echo) = (Inbox::default(), 0);
        let (mut splitter, mut last_frame) = (Splitter::new(), 0);
        let mut shown = clock::now();
        while connection.close_reason().is_none() {
            // The same picture over and over, so that none has to be asked for again.
            if let Some(picture) = &picture
                && clock::now().saturating_sub(shown) > 100_000_000
            {
                shown = clock::now();
                let mut frame = Vec::new();
                VideoHeader {
                    codec: VideoCodec::Hevc,
                    keyframe: true,
                    width: 1920,
                    height: 1080,
                    composed: shown,
                    captured: shown,
                    encoded: shown,
                }
                .write(&mut frame);
                frame.extend(&picture[..]);
                let _ = splitter.split(last_frame + 1, &frame, 0, |payload| {
                    let _ = sender.send(Kind::Video, payload);
                    Ok(())
                });
                last_frame += 1;
            }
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
                last_frame,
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
