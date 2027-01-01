//! For the tests: a PC without a screen. Its picture is dark, and light while a key or button is held, so
//! that one can see in the picture when something has arrived.

#![allow(clippy::unwrap_used)]

use net::{Event, Node, Store};
use proto::wire::{InputEvent, VideoCodec};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use stream::clock;
use stream::picture::{EncodedFrame, FrameTimes, Size};
use stream::serve::{self, Encoder, Input, Sound, Sources, Wish};

/// Four pictures, each of which needs no other: two dark ones and two light ones.
const H264: &[u8] = include_bytes!("clip/clip.avc");
const H265: &[u8] = include_bytes!("clip/clip.hevc");

/// On this PC, the real one keeps its keys where only this user gets at them.
pub fn open(folder: &Path) -> net::Result<Store> {
    Store::with_key(folder, &[7; 32])
}

pub fn pictures(codec: VideoCodec) -> Vec<Vec<u8>> {
    let (bytes, delimiter): (_, &[u8]) = match codec {
        VideoCodec::H264 => (H264, &[0, 0, 0, 1, 9]),
        _ => (H265, &[0, 0, 0, 1, 0x46]),
    };
    let starts = bytes.windows(delimiter.len()).enumerate();
    let starts = starts.filter(|(_, bytes)| *bytes == delimiter);
    let mut starts: Vec<usize> = starts.map(|(at, _)| at).collect();
    starts.push(bytes.len());
    starts
        .windows(2)
        .map(|part| bytes[part[0]..part[1]].to_vec())
        .collect()
}

#[derive(Default)]
pub struct Heard {
    pub events: Mutex<Vec<InputEvent>>,
    held: AtomicBool,
}

pub struct StandIn {
    pub node: Arc<Node>,
    pub heard: Arc<Heard>,
}

impl StandIn {
    pub fn start(folder: &Path) -> Self {
        let address = "127.0.0.1:0".parse().unwrap();
        let (node, mut events) = Node::bind(address, "PC", open(folder).unwrap()).unwrap();
        let heard = Arc::new(Heard::default());
        tokio::spawn({
            let heard = heard.clone();
            async move {
                while let Some(event) = events.recv().await {
                    if let Event::Connected(session) = event {
                        tokio::spawn(serve::serve(session, sources(heard.clone())));
                    }
                }
            }
        });
        Self {
            node: Arc::new(node),
            heard,
        }
    }
}

fn sources(heard: Arc<Heard>) -> Sources {
    let for_input = heard.clone();
    Sources {
        video: Some(Box::new(move |wish: &Wish| {
            Ok(Box::new(Pictures {
                all: pictures(wish.codec),
                every: Duration::from_secs(1) / u32::from(wish.max_fps),
                count: 0,
                heard,
            }) as _)
        })),
        sound: Some(Box::new(|| Ok(Box::new(Silence) as _))),
        input: Some(Box::new(move |input| match input {
            Input::Event(event) => {
                match event {
                    InputEvent::Key { down, .. } | InputEvent::Button { down, .. } => {
                        for_input.held.store(down, Relaxed);
                    }
                    _ => {}
                }
                for_input.events.lock().unwrap().push(event);
            }
            Input::LetGo => for_input.held.store(false, Relaxed),
        })),
        usual_mbps: 20,
        max_mbps: None,
    }
}

struct Pictures {
    all: Vec<Vec<u8>>,
    every: Duration,
    count: usize,
    heard: Arc<Heard>,
}

impl Encoder for Pictures {
    fn next(&mut self, _: bool, _: Duration) -> Result<Option<EncodedFrame>, String> {
        std::thread::sleep(self.every);
        self.count += 1;
        let light = usize::from(self.heard.held.load(Relaxed));
        Ok(Some(EncodedFrame {
            data: self.all[light * 2 + self.count % 2].clone(),
            keyframe: true,
            size: Size {
                width: 640,
                height: 360,
            },
            id: 0,
            times: FrameTimes {
                captured: clock::now(),
                ..FrameTimes::default()
            },
        }))
    }

    fn set_bitrate(&mut self, _: u64) {}
}

/// What Opus makes of 5 ms without a sound.
pub const QUIET: [u8; 3] = [0xe4, 0xff, 0xfe];

struct Silence;

impl Sound for Silence {
    fn next(&mut self, _: Duration) -> Result<Option<(Vec<u8>, u64)>, String> {
        std::thread::sleep(Duration::from_millis(5));
        Ok(Some((QUIET.into(), clock::now())))
    }
}

/// Everything that a browser needs, with the stand-in as the PC.
pub fn options(folder: &Path, pc: &StandIn, port: u16) -> crate::Options {
    let node = pc.node.clone();
    crate::Options {
        folder: folder.into(),
        open,
        host: pc.node.address().unwrap(),
        address: ([127, 0, 0, 1], port).into(),
        begin_thread: || {},
        forget: Box::new(move |id| node.store().remove(id).unwrap()),
    }
}
