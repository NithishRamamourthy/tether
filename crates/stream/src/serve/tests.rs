use super::*;
use crate::assembler::Frame;
use crate::{Link, Simulation, Sink, clock};
use net::{Device, Event, Node, Store};
use proto::wire::{AudioPacket, CursorState};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::SeqCst};

/// A phone and a PC on this machine that trust each other, and a session from the PC.
async fn session(test: &str) -> (Session, Session, [Node; 2]) {
    let node = |name: &str| {
        let folder =
            std::env::temp_dir().join(format!("tether-serve-{test}-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let store = Store::with_key(folder, &[7; 32]).unwrap();
        Node::bind(([127, 0, 0, 1], 0).into(), name, store).unwrap()
    };
    let ((phone, mut events), (pc, _)) = (node("phone"), node("pc"));
    for (a, b) in [(&phone, &pc), (&pc, &phone)] {
        let device = Device {
            id: b.id(),
            name: "other".into(),
        };
        a.store().trust(device).unwrap();
    }
    let address = [phone.address().unwrap()];
    let viewer = pc.connect(&address, phone.id()).await.unwrap();
    let Some(Event::Connected(host)) = events.recv().await else {
        panic!("no session");
    };
    (host, viewer, [phone, pc])
}

const START: Start = Start {
    codec: VideoCodec::Hevc,
    max_fps: 200,
    max_mbps: 10,
    audio: true,
    second_monitor: None,
    match_display: None,
};

/// Every picture holds its number and whether it needs the one before.
struct Counting {
    number: u32,
    bitrate: Arc<AtomicU64>,
}

impl Encoder for Counting {
    fn next(&mut self, keyframe: bool, _: Duration) -> Result<Option<EncodedFrame>, Problem> {
        std::thread::sleep(Duration::from_millis(5));
        self.number += 1;
        let now = clock::now();
        let mut data = vec![0; 3000];
        data[..4].copy_from_slice(&self.number.to_be_bytes());
        Ok(Some(EncodedFrame {
            data,
            keyframe,
            size: Size {
                width: 1080,
                height: 2400,
            },
            id: 0,
            times: crate::picture::FrameTimes {
                composed: now,
                captured: now,
                ..Default::default()
            },
        }))
    }

    fn set_bitrate(&mut self, bitrate: u64) {
        self.bitrate.store(bitrate, SeqCst);
    }
}

struct Ticking(u8);

impl Sound for Ticking {
    fn next(&mut self, _: Duration) -> Result<Option<(Vec<u8>, Ns)>, Problem> {
        std::thread::sleep(Duration::from_millis(5));
        self.0 = self.0.wrapping_add(1);
        Ok(Some((vec![self.0; 40], clock::now())))
    }
}

#[derive(Default)]
struct Seen {
    frames: Mutex<Vec<(u32, bool, u32)>>,
    sounds: AtomicU32,
}

impl Sink for Seen {
    fn frame(&self, frame: Frame, _: Ns) {
        let number = u32::from_be_bytes(frame.data[..4].try_into().unwrap());
        lock(&self.frames).push((frame.id, frame.header.keyframe, number));
    }
    fn waiting(&self) -> usize {
        0
    }
    fn sound(&self, _: &AudioPacket) {
        self.sounds.fetch_add(1, SeqCst);
    }
    fn cursor(&self, cursor: CursorState) {
        // Otherwise the viewer would switch to raw movements.
        assert!(cursor.visible && cursor.inside);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_is_seen_heard_and_touched_despite_loss() {
    let (host, mut viewer, _nodes) = session("seen").await;
    let inputs = Arc::new(Mutex::new(Vec::new()));
    let bitrate = Arc::new(AtomicU64::new(0));
    let sources = Sources {
        video: Some({
            let bitrate = bitrate.clone();
            Box::new(move |wish| {
                assert_eq!((wish.max_fps, wish.bitrate), (200, 8_000_000));
                Ok(Box::new(Counting { number: 0, bitrate }))
            })
        }),
        sound: Some(Box::new(|| Ok(Box::new(Ticking(0))))),
        input: Some({
            let inputs = inputs.clone();
            Box::new(move |input| lock(&inputs).push(input))
        }),
        usual_mbps: 20,
        max_mbps: Some(8),
    };
    let served = tokio::spawn(serve(host, sources));
    control::send(&mut viewer.control.0, &Control::Start(START))
        .await
        .unwrap();
    let Control::Started { port } = control::receive(&mut viewer.control.1).await.unwrap() else {
        panic!("not started");
    };
    let (sender, receiver) = net::media::open(&viewer, Role::Viewer, Some(port)).unwrap();
    let (link, seen) = (Arc::new(Link::new(sender)), Arc::new(Seen::default()));
    let threads = [
        std::thread::spawn({
            let (link, seen) = (link.clone(), seen.clone());
            let bad = Simulation {
                loss: 2.0,
                mbps: 0.0,
            };
            move || link.receive(&*seen, receiver, Some(bad)).unwrap()
        }),
        std::thread::spawn({
            let link = link.clone();
            move || link.keep_host_informed()
        }),
    ];
    tokio::time::sleep(Duration::from_millis(300)).await;
    let event = InputEvent::MoveTo { x: 100, y: 200 };
    link.input(event);
    tokio::time::sleep(Duration::from_millis(1700)).await;
    link.stop();
    viewer.connection.close(0u32.into(), b"");
    tokio::time::timeout(Duration::from_secs(5), served)
        .await
        .expect("it ends with the connection")
        .unwrap()
        .unwrap();
    for thread in threads {
        thread.join().unwrap();
    }
    let frames = lock(&seen.frames);
    assert!(frames.len() > 80, "{} pictures", frames.len());
    // What can be decoded: a keyframe, or the successor of the one before.
    assert!(frames[0].1);
    for pair in frames.windows(2) {
        let whole = pair[1].0 == pair[0].0 + 1 && pair[1].2 == pair[0].2 + 1;
        assert!(pair[1].1 || whole, "{pair:?}");
    }
    assert!(seen.sounds.load(SeqCst) > 80);
    let inputs = lock(&inputs);
    assert_eq!(inputs.first(), Some(&Input::Event(event)));
    assert_eq!(inputs.last(), Some(&Input::LetGo));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_fails_tells_the_viewer_why() {
    let (host, mut viewer, _nodes) = session("fails").await;
    let sources = Sources {
        video: Some(Box::new(|_| Err("The camera is in use.".into()))),
        sound: None,
        input: None,
        usual_mbps: 10,
        max_mbps: None,
    };
    let served = tokio::spawn(serve(host, sources));
    control::send(&mut viewer.control.0, &Control::Start(START))
        .await
        .unwrap();
    let mut said = Vec::new();
    while let Ok(message) = control::receive(&mut viewer.control.1).await {
        let ends = matches!(message, Control::Failed(_));
        said.push(message);
        if ends {
            viewer.connection.close(0u32.into(), b"");
        }
    }
    let why = Control::Failed("The camera is in use.".into());
    assert!(said.contains(&why), "{said:?}");
    served.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_monitor_is_refused() {
    let (host, mut viewer, _nodes) = session("second").await;
    let sources = Sources {
        video: None,
        sound: None,
        input: None,
        usual_mbps: 10,
        max_mbps: None,
    };
    let served = tokio::spawn(serve(host, sources));
    let start = Start {
        second_monitor: Some((1920, 1080)),
        ..START
    };
    control::send(&mut viewer.control.0, &Control::Start(start))
        .await
        .unwrap();
    let answer = control::receive(&mut viewer.control.1).await.unwrap();
    assert!(matches!(answer, Control::Failed(_)), "{answer:?}");
    viewer.connection.close(0u32.into(), b"");
    served.await.unwrap().unwrap();
}
