//! What the threads of one session share.

use crate::Options;
use crate::rate::Rate;
use media::clock::{self, Ns};
use media::handoff::Handoff;
use media::{Display, EncodedFrame};
use net::media::MediaSender;
use proto::packet::Kind;
use proto::wire::{CursorState, Report, Start, Status};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;
use windows::Win32::Foundation::RECT;

/// One frame being sent and one waiting. Beyond that the host waits instead of capturing.
const MAX_PENDING: usize = 1;

pub struct Shared {
    pub options: Options,
    /// The virtual display, if that is what the viewer shows.
    pub second: Option<Display>,
    /// The virtual display that stands in for the real ones, to match the viewer's screen.
    pub matched: Option<Display>,
    pub start: Start,
    pub sender: MediaSender,
    /// The viewer runs here too, which happens only in tests.
    pub same_machine: bool,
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
    pub cursor: Mutex<CursorState>,
    /// Where the captured display is on the desktop.
    pub display: Mutex<Option<RECT>>,
    /// The newest report's time, and when it arrived.
    echo: Mutex<(Ns, Ns)>,
}

impl Shared {
    pub fn new(
        options: Options,
        second: Option<Display>,
        matched: Option<Display>,
        start: Start,
        sender: MediaSender,
        same_machine: bool,
    ) -> Self {
        Self {
            options,
            second,
            matched,
            start,
            sender,
            same_machine,
            frames: Handoff::new(MAX_PENDING),
            rate: Mutex::new(Rate::new(0, Instant::now())),
            stop: AtomicBool::new(false),
            heard: AtomicU64::new(0),
            broken: AtomicU64::new(0),
            last_frame: AtomicU32::new(0),
            next_input: AtomicU32::new(0),
            shift: AtomicI32::new(0),
            // Until it has been looked at, do not claim that a program hides it.
            cursor: Mutex::new(CursorState {
                visible: true,
                inside: true,
                ..Default::default()
            }),
            display: Mutex::default(),
            echo: Mutex::default(),
        }
    }

    /// The display to stream.
    pub fn source(&self) -> media::Result<Display> {
        match self.second.or(self.matched) {
            Some(display) => Ok(display),
            None => Display::find(self.options.display),
        }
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
    pub fn silence(&self) -> Option<std::time::Duration> {
        match self.heard.load(Relaxed) {
            0 => None,
            heard => Some(std::time::Duration::from_nanos(
                clock::now().saturating_sub(heard),
            )),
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

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
