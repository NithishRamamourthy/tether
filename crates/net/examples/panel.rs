//! Pretends to be a PC with a panel: made-up readings, music, games and friends. It prints what a
//! phone asks for, and does nothing to this machine.
//!
//! It pairs only with whoever types its PIN. The messages are those of `crates/panel/MESSAGES.md`.
//! `cargo run -p net --example panel -- FOLDER PORT [NAME [PICTURES]]`, where the folder PICTURES
//! may hold `album.jpg` and `0.jpg` to `5.jpg`.

use net::{Event, Node, Panel, Store};
use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

const GAMES: [(&str, &str); 6] = [
    ("Lake Rider", "Steam"),
    ("Red Ridge", "Epic"),
    ("Hollow Keep", "Steam"),
    ("Star Courier", "Steam"),
    ("Dune Line", "Epic"),
    ("Northwind", "Steam"),
];
const TOPICS: [&str; 7] = ["stats", "media", "volume", "keys", "games", "ai", "discord"];

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().ok_or("the folder is missing")?;
    let port = args.next().ok_or("the port is missing")?.parse()?;
    let name = args.next().unwrap_or_else(|| "Stand-in".into());
    let pictures = PathBuf::from(args.next().unwrap_or_default());
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let (node, mut events) = Node::bind(address, &name, Store::open(Path::new(&folder))?)?;
    println!("PIN {}", node.show_pin()?);
    while let Some(event) = events.recv().await {
        match event {
            Event::Mouse(mouse) => mouse.refuse(),
            Event::Panel(panel) => {
                println!("panel of {}", panel.device.name);
                let pictures = pictures.clone();
                tokio::spawn(async move {
                    if let Err(error) = serve(panel, &pictures).await {
                        println!("{error}");
                    }
                    println!("gone");
                });
            }
            Event::Paired(device) => println!("paired with {}", device.name),
            Event::PairingFailed(error) => println!("not paired: {error}"),
            Event::Handed(_) => {}
            Event::Connected(_) => println!("a session, which this cannot do"),
        }
    }
    Ok(())
}

/// What the phone can change.
struct Pc {
    second: u64,
    playing: bool,
    /// In seconds.
    position: u64,
    output: String,
    microphone_muted: bool,
    muted: bool,
}

impl Pc {
    fn state(&self, topic: &str) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let wave = |middle: f64, high: f64, speed: f64| {
            let t = self.second as f64 * speed;
            (middle + high * (t.sin() * 0.6 + (t * 2.7).sin() * 0.4)) as u64
        };
        let value = match topic {
            "stats" => format!(
                r#"{{"cpu":{},"gpu":{},"gpu_temp":62,"memory":{{"used":19700000000,"total":34359738368}},
                "disk":{{"busy":3,"used":610,"total":1000}},"network":{{"down":{},"up":300000}}}}"#,
                wave(34.0, 14.0, 0.9),
                wave(70.0, 12.0, 0.6),
                wave(4_200_000.0, 900_000.0, 0.5),
            ),
            "media" => format!(
                r#"{{"player":"a","players":[{{"id":"a","name":"Apple Music"}},{{"id":"b","name":"Browser"}}],
                "title":"Harbour Lights","artist":"Nora Vale","album":"","playing":{},"position":{},"length":214000,
                "can_seek":true,"can_next":true,"can_previous":true,"picture":"media:1"}}"#,
                self.playing,
                self.position * 1000
            ),
            "volume" => format!(
                r#"{{"output":{{"percent":{},"muted":false}},"apps":[{{"id":"1","name":"Apple Music","percent":48,"muted":false}},
                {{"id":"2","name":"Discord","percent":80,"muted":false}},{{"id":"3","name":"Browser","percent":30,"muted":true}},
                {{"id":"4","name":"Lake Rider","percent":72,"muted":false}}],"microphone":{{"muted":{}}}}}"#,
                self.output, self.microphone_muted
            ),
            "keys" => {
                let keys = [
                    ("Editor", "code"),
                    ("Browser", "web"),
                    ("Projects", "folder"),
                    ("Screenshot", "shot"),
                    ("Work set-up", "star"),
                    ("Break", "cup"),
                ]
                .map(|(name, icon)| {
                    format!(r#"{{"id":"{icon}","name":"{name}","icon":"{icon}"}}"#)
                });
                format!(
                    r#"{{"keys":[{}],"lock":true,"power":true}}"#,
                    keys.join(",")
                )
            }
            "games" => {
                let games = GAMES.iter().enumerate().map(|(i, (name, store))| {
                    format!(r#"{{"id":"steam:{i}","name":"{name}","store":"{store}","picture":"games:{i}"}}"#)
                });
                format!("[{}]", games.collect::<Vec<_>>().join(","))
            }
            "ai" => format!(
                r#"{{"claude":{{"limits":[{{"name":"5 hours","percent":62,"resets":{}}},{{"name":"Week","percent":38,"resets":{}}}],
                "read":{},"note":null}},"codex":{{"limits":[{{"name":"5 hours","percent":12,"resets":{}}},
                {{"name":"Week","percent":9,"resets":{}}}],"read":{now},"note":null}},"sessions":[
                {{"name":"Portfolio","tool":"Claude","state":"working"}},{{"name":"Tether","tool":"Claude","state":"waiting"}},
                {{"name":"Scripts","tool":"Codex","state":"done"}}]}}"#,
                now + 1600,
                now + 300_000,
                now - 200,
                now + 9000,
                now + 400_000
            ),
            _ => format!(
                r#"{{"state":"ready","note":{},"muted":{},"deafened":false,"channel":{{"id":"1","name":"Game night",
                "server":"Weekend Crew","people":[{{"id":"1","name":"Ana","speaking":{},"muted":false,"me":false}},
                {{"id":"2","name":"Milo","speaking":false,"muted":false,"me":false}},
                {{"id":"3","name":"Rui","speaking":false,"muted":true,"me":false}},
                {{"id":"4","name":"Yara","speaking":false,"muted":false,"me":true}}]}},
                "channels":[{{"id":"1","name":"Game night","server":"Weekend Crew","people":4}},
                {{"id":"9","name":"Lounge","server":"Weekend Crew","people":2}}]}}"#,
                if self.muted {
                    "\"Discord unmutes you when the panel closes\""
                } else {
                    "null"
                },
                self.muted,
                self.second % 8 < 6
            ),
        };
        format!(r#"{{"{topic}":{value}}}"#).replace('\n', "")
    }

    /// Returns an error to show, if there is one.
    fn act(&mut self, request: &str) -> Option<&'static str> {
        if request.contains(r#""media":"toggle""#) {
            self.playing = !self.playing;
        } else if let Some(position) = number(request, r#""seek":"#) {
            self.position = position.parse().unwrap_or(0) / 1000;
        } else if let Some(percent) = number(request, r#""output":{"percent":"#) {
            self.output = percent;
        } else if request.contains(r#""mute_microphone":"#) {
            self.microphone_muted = request.contains("true");
        } else if request.contains(r#""discord":{"mute":"#) {
            self.muted = request.contains("true");
        } else if request.contains(r#""key":"cup""#) {
            return Some("this shortcut opens something that is not there");
        }
        None
    }
}

/// The digits after `before`.
fn number(text: &str, before: &str) -> Option<String> {
    let rest = &text[text.find(before)? + before.len()..];
    Some(rest.chars().take_while(char::is_ascii_digit).collect())
}

async fn serve(panel: Panel, pictures: &Path) -> Result<(), Box<dyn Error>> {
    let (mut output, mut input) = panel.stream;
    let (sender, mut requests) = mpsc::channel(64);
    tokio::spawn(async move {
        loop {
            let mut length = [0; 4];
            if input.read_exact(&mut length).await.is_err() {
                return;
            }
            let mut bytes = vec![0; (u32::from_be_bytes(length) as usize).min(4096)];
            if input.read_exact(&mut bytes).await.is_err() {
                return;
            }
            let request = String::from_utf8_lossy(&bytes).into_owned();
            if sender.send(request).await.is_err() {
                return;
            }
        }
    });
    let mut pc = Pc {
        second: 0,
        playing: true,
        position: 96,
        output: "64".into(),
        microphone_muted: false,
        muted: false,
    };
    let mut watched = Vec::new();
    let mut told = vec![String::new(); TOPICS.len()];
    let mut clock = tokio::time::interval(Duration::from_secs(1));
    loop {
        let mut answers = Vec::new();
        tokio::select! {
            _ = clock.tick() => {
                pc.second += 1;
                pc.position = (pc.position + u64::from(pc.playing)) % 214;
            }
            request = requests.recv() => {
                let Some(request) = request else { return Ok(()) };
                println!("{request}");
                if request.starts_with(r#"{"watch""#) {
                    watched = TOPICS.map(|t| request.contains(&format!("\"{t}\""))).to_vec();
                    told.fill(String::new());
                } else if let Some(name) = request.strip_prefix(r#"{"picture":""#) {
                    let name = name.trim_end_matches("\"}");
                    let file = match name.split_once(':') {
                        Some(("games", i)) => format!("{}.jpg", number(i, "").unwrap_or_default()),
                        _ => "album.jpg".into(),
                    };
                    let data = std::fs::read(pictures.join(file))
                        .map_or("null".into(), |bytes| format!("\"{}\"", base64(&bytes)));
                    answers.push(format!(r#"{{"picture":{{"name":"{name}","data":{data}}}}}"#));
                } else if let Some(words) = pc.act(&request) {
                    answers.push(format!(r#"{{"failed":"{words}"}}"#));
                }
            }
        }
        for (i, _) in watched.iter().enumerate().filter(|(_, on)| **on) {
            let now = pc.state(TOPICS[i]);
            if told[i] != now {
                answers.push(now.clone());
                told[i] = now;
            }
        }
        for answer in answers {
            output
                .write_all(&(answer.len() as u32).to_be_bytes())
                .await?;
            output.write_all(answer.as_bytes()).await?;
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let bits = (0..3).fold(0, |bits, i| {
            bits << 8 | u32::from(chunk.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            text.push(if i <= chunk.len() {
                LETTERS[(bits >> (18 - 6 * i) & 63) as usize].into()
            } else {
                '='
            });
        }
    }
    text
}
