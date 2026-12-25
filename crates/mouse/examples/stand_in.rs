//! Stands in for the other computer, for tests of the shared mouse with a single one.
//!
//! `stand_in FOLDER PORT SECONDS [COMMAND@SECOND]...`, where FOLDER holds the pairing. It prints
//! what arrives and sends the commands at their time: `enter`, `move:DX,DY`, `take`, `pause`,
//! `resume`, `key:SCAN`, `silence`.

use net::{Event, Node, Store};
use proto::wire::InputEvent;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;
use tokio::time::{Instant, sleep_until};

const LENGTH: usize = 6;

fn message(command: &str) -> Vec<[u8; LENGTH]> {
    let input = |event: InputEvent| {
        let mut out = [1; LENGTH];
        out[1..].copy_from_slice(&event.encode());
        out
    };
    let (name, value) = command.split_once(':').unwrap_or((command, ""));
    match name {
        "enter" => vec![[2, 128, 0, 0, 0, 0]],
        "take" => vec![[3, 0, 0, 0, 0, 0]],
        "pause" => vec![[5, 1, 0, 0, 0, 0]],
        "resume" => vec![[5, 0, 0, 0, 0, 0]],
        "move" => {
            let (dx, dy) = value.split_once(',').expect("two numbers");
            let number = |text: &str| text.parse().expect("a number");
            let (dx, dy) = (number(dx), number(dy));
            vec![input(InputEvent::MoveBy { dx, dy })]
        }
        "key" => {
            let scan = value.parse().expect("a scan code");
            let key = |down| {
                input(InputEvent::Key {
                    scan,
                    extended: false,
                    down,
                })
            };
            vec![key(true), key(false)]
        }
        _ => panic!("unknown command {command}"),
    }
}

fn describe(bytes: &[u8; LENGTH]) -> String {
    match bytes[0] {
        1 => format!("{:?}", InputEvent::parse(&bytes[1..])),
        2 => format!("enter at {}", u16::from_be_bytes([bytes[1], bytes[2]])),
        3 => "take".into(),
        4 => format!("neighbour {}", bytes[1]),
        5 => format!("pause {}", bytes[1]),
        _ => format!("{bytes:?}"),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, port, seconds, commands @ ..] = &args[..] else {
        return Err("see the top of this file".into());
    };
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port.parse()?));
    let (_node, mut events) = Node::bind(address, "Stand-in", Store::open(Path::new(folder))?)?;
    println!("ready");
    let mut mouse = loop {
        if let Some(Event::Mouse(mouse)) = events.recv().await {
            break mouse;
        }
    };
    println!("{} is here", mouse.device.name);
    let start = Instant::now();
    let mut plan = Vec::new();
    for command in commands {
        let (command, at) = command.split_once('@').ok_or("a command needs a time")?;
        plan.push((start + Duration::from_secs_f32(at.parse()?), command));
    }
    plan.sort_by_key(|(at, _)| *at);
    let mut plan = plan.into_iter().peekable();
    let end = start + Duration::from_secs(seconds.parse()?);
    let mut beat = tokio::time::interval(Duration::from_millis(300));
    let mut is_silent = false;
    let (to_peer, from_peer) = &mut mouse.stream;
    let mut bytes = [0; LENGTH];
    let mut filled = 0;
    loop {
        let next = plan.peek().map_or(end, |(at, _)| *at);
        tokio::select! {
            read = from_peer.read(&mut bytes[filled..]) => {
                let Ok(Some(count)) = read else {
                    println!("closed: {:?}", mouse.connection.closed().await);
                    return Ok(());
                };
                filled += count;
                if filled == LENGTH {
                    filled = 0;
                    if bytes[0] != 6 {
                        println!("{:.2} {}", start.elapsed().as_secs_f32(), describe(&bytes));
                    }
                }
            }
            () = sleep_until(next) => match plan.next() {
                Some((_, "silence")) => is_silent = true,
                Some((_, command)) => {
                    println!("{:.2} -> {command}", start.elapsed().as_secs_f32());
                    to_peer.write_all(message(command).as_flattened()).await?;
                }
                None => {
                    println!("the end");
                    mouse.connection.close(100u32.into(), b"");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    return Ok(());
                }
            },
            _ = beat.tick(), if !is_silent => {
                to_peer.write_all(&[6, 0, 0, 0, 0, 0]).await?;
            }
        }
    }
}
