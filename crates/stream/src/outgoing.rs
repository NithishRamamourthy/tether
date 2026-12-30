//! What the threads of a host share about one viewer, on every system.

use crate::clock::{self, Ns};
use crate::handoff::Handoff;
use crate::lock;
use crate::picture::EncodedFrame;
use crate::rate::Rate;
use net::media::MediaSender;
use proto::packet::Kind;
use proto::wire::{AudioPacket, CursorState, Report, Start, Status};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// One frame being sent and one waiting. Beyond that the host waits instead of capturing.
const MAX_PENDING: usize = 1;

/// How long a viewer's limit holds after its last word.
const LIMIT_LIFETIME: Duration = Duration::from_secs(3);

pub struct Outgoing {
    pub start: Start,
    pub sender: MediaSender,
    pub frames: Handoff<EncodedFrame>,
    pub rate: Mutex<Rate>,
    stop: AtomicBool,
    /// When the viewer last sent something authentic. Zero before the first packet.
    heard: AtomicU64,
    /// The viewer's [`Report::broken`], plus one. Zero if the picture is whole.
    broken: AtomicU64,
    pub last_frame: AtomicU32,
    pub next_input: AtomicU32,
    /// By how many nanoseconds the viewer wants the next pictures later. Zero once that is done.
    pub shift: AtomicI32,
    /// The viewer's decoder manages this many pictures a second, and when it said so.
    most: Mutex<Option<(u32, Instant)>>,
    pub cursor: Mutex<CursorState>,
    /// The newest report's time, and when it arrived.
    echo: Mutex<(Ns, Ns)>,
}

impl Outgoing {
    pub fn new(start: Start, sender: MediaSender) -> Self {
        Self {
            start,
            sender,
            frames: Handoff::new(MAX_PENDING),
            rate: Mutex::new(Rate::new(0, Instant::now())),
            stop: AtomicBool::new(false),
            heard: AtomicU64::new(0),
            broken: AtomicU64::new(0),
            last_frame: AtomicU32::new(0),
            next_input: AtomicU32::new(0),
            shift: AtomicI32::new(0),
            most: Mutex::default(),
            // Until it has been looked at, do not claim that a program hides it.
            cursor: Mutex::new(CursorState {
                visible: true,
                inside: true,
                ..Default::default()
            }),
            echo: Mutex::default(),
        }
    }

    /// The most that the encoder may produce, in bits a second.
    ///
    /// `own` is a limit of this device, in Mbit/s, and `usual` what suits the picture.
    pub fn limit(&self, own: Option<u32>, usual: u32) -> u64 {
        let theirs = Some(u32::from(self.start.max_mbps)).filter(|&mbps| mbps > 0);
        let mbps = match (own, theirs) {
            (Some(a), Some(b)) => a.min(b),
            (Some(limit), None) | (None, Some(limit)) => limit,
            (None, None) => usual,
        };
        u64::from(mbps.clamp(3, 500)) * 1_000_000
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
        self.frames.close();
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Relaxed)
    }

    pub fn heard_now(&self) {
        self.heard.store(clock::now(), Relaxed);
    }

    /// Time since the viewer last sent something, or `None` before that.
    pub fn silence(&self) -> Option<Duration> {
        match self.heard.load(Relaxed) {
            0 => None,
            heard => Some(Duration::from_nanos(clock::now().saturating_sub(heard))),
        }
    }

    pub fn reported(&self, report: &Report) {
        {
            let mut echo = lock(&self.echo);
            if report.time <= echo.0 {
                return; // A newer one overtook it.
            }
            *echo = (report.time, clock::now());
        }
        let broken = report.broken.map_or(0, |id| u64::from(id) + 1);
        self.broken.store(broken, Relaxed);
        lock(&self.rate).report(report, Instant::now());
    }

    /// The viewer sent a [`Kind::Limit`].
    pub fn limited(&self, payload: &[u8]) {
        if let &[most @ 1..=u8::MAX] = payload {
            *lock(&self.most) = Some((most.into(), Instant::now()));
        }
    }

    /// How many pictures a second to make of `usual`. A viewer repeats its limit while it holds.
    pub fn frame_rate(&self, usual: u32) -> u32 {
        match *lock(&self.most) {
            Some((most, at)) if at.elapsed() < LIMIT_LIFETIME => usual.min(most),
            _ => usual,
        }
    }

    /// Whether the viewer needs a newer keyframe than `last`.
    pub fn needs_keyframe(&self, last: u32) -> bool {
        self.broken.load(Relaxed) > u64::from(last)
    }

    pub fn send_status(&self) {
        let (echo, arrived) = *lock(&self.echo);
        let cursor = *lock(&self.cursor);
        let now = clock::now();
        let status = Status {
            echo,
            echo_age: now.saturating_sub(arrived),
            time: now,
            last_frame: self.last_frame.load(Relaxed),
            next_input: self.next_input.load(Relaxed),
            cursor,
        };
        let mut payload = Vec::with_capacity(64);
        status.write(&mut payload);
        // Fails only when the key derivation does; the video thread reports that.
        let _ = self.sender.send(Kind::Status, &payload);
    }
}

/// Numbers the slices of sound, and sends each one twice, so that a lost packet is no gap.
#[derive(Default)]
pub struct SoundPackets {
    number: u32,
    previous: Vec<u8>,
    payload: Vec<u8>,
}

impl SoundPackets {
    /// Sends one compressed slice that was recorded at `time`.
    pub fn send(&mut self, outgoing: &Outgoing, current: Vec<u8>, time: Ns) {
        self.send_with(&outgoing.sender, current, time);
    }

    pub(crate) fn send_with(&mut self, sender: &MediaSender, current: Vec<u8>, time: Ns) {
        if current.is_empty() || current.len() > AudioPacket::MAX_SLICE {
            return;
        }
        self.payload.clear();
        AudioPacket {
            number: self.number,
            time,
            current: &current,
            previous: &self.previous,
        }
        .write(&mut self.payload);
        // Fails only when the key derivation does; the video thread reports that.
        let _ = sender.send(Kind::Audio, &self.payload);
        self.number = self.number.wrapping_add(1);
        self.previous = current;
    }
}
