//! The viewer's microphone, as one of this machine. It plays into the virtual microphone that
//! comes with Steam, and only while something arrives.

use crate::shared::lock;
use proto::wire::AudioPacket;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use stream::sound::Sound;

/// Without a packet for this long, the viewer has turned it off.
const QUIET: Duration = Duration::from_secs(10);

/// Dropping it ends the sound.
#[derive(Default)]
pub struct Hearing {
    current: Option<Current>,
}

struct Current {
    sound: Arc<Mutex<Sound>>,
    /// Set when nobody plays it any more.
    over: Arc<AtomicBool>,
    heard: Instant,
}

impl Hearing {
    pub fn push(&mut self, packet: &AudioPacket) {
        if self.current.as_ref().is_none_or(|c| c.over.load(Relaxed)) {
            self.current = Current::start();
        }
        if let Some(current) = &mut self.current {
            current.heard = Instant::now();
            lock(&current.sound).push(packet);
        }
    }

    /// Call from time to time.
    pub fn check(&mut self) {
        self.current.take_if(|c| c.heard.elapsed() > QUIET);
    }
}

impl Current {
    fn start() -> Option<Self> {
        let sound = Arc::new(Mutex::new(audio::sound().ok()?));
        let over = Arc::new(AtomicBool::new(false));
        let (source, end) = (sound.clone(), over.clone());
        let work = move || {
            let fill = |out: &mut [audio::Sample]| lock(&source).pull(out);
            audio::microphone::run(|| end.load(Relaxed), fill, |_| end.store(true, Relaxed));
            end.store(true, Relaxed);
        };
        let thread = thread::Builder::new().name("host microphone".into());
        thread.spawn(work).ok()?;
        Some(Self {
            sound,
            over,
            heard: Instant::now(),
        })
    }
}

impl Drop for Current {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
    }
}
