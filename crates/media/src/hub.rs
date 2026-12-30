//! One capture for several viewers.
//!
//! Windows allows one capture of a display for each process. So all viewers of a display share a
//! hub, each through its own [`View`]. There is no thread for it: a viewer that finds nothing new
//! captures itself and tells the others. With one viewer that is the same as capturing alone.

use crate::capture::{CaptureEvent, Capturer};
use crate::clock;
use crate::window::{Window, WindowCapturer};
use crate::{CapturedFrame, Display, FrameTimes, Gpu, MediaError, Result, Size};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// What a hub captures from. The tests have one without a screen.
trait Source: Send {
    type Frame: Clone + Send;
    fn next(&mut self, timeout: Duration) -> Result<Event<Self::Frame>>;
    /// Whether Windows denies access now.
    fn is_shut_out(&self) -> bool {
        false
    }
    fn want_hdr(&mut self, _wants: bool) {}
}

enum Event<F> {
    Frame(F),
    Idle,
    Resized(Size),
}

/// Everything that Windows lets us capture.
enum Capture {
    Display(Capturer),
    Window(WindowCapturer),
}

impl Source for Capture {
    type Frame = CapturedFrame;

    fn next(&mut self, timeout: Duration) -> Result<Event<CapturedFrame>> {
        let event = match self {
            Self::Display(capturer) => capturer.next_frame(timeout)?,
            Self::Window(capturer) => capturer.next_frame(timeout)?,
        };
        Ok(match event {
            CaptureEvent::Frame(frame) => Event::Frame(frame),
            CaptureEvent::Idle => Event::Idle,
            CaptureEvent::Resized(size) => Event::Resized(size),
        })
    }

    fn is_shut_out(&self) -> bool {
        matches!(self, Self::Display(capturer) if capturer.is_shut_out())
    }

    fn want_hdr(&mut self, wants: bool) {
        if let Self::Display(capturer) = self {
            capturer.want_hdr(wants);
        }
    }
}

struct Hub<S: Source> {
    /// `None` once it broke. Only who set `busy` locks it.
    source: Mutex<Option<S>>,
    state: Mutex<State<S::Frame>>,
    news: Condvar,
    /// How many viewers cannot show HDR. While there are any, nobody gets it.
    without_hdr: AtomicU32,
}

struct State<F> {
    /// Someone captures right now.
    busy: bool,
    broken: bool,
    shut_out: bool,
    /// The newest image and its number, which starts at 1.
    newest: Option<F>,
    number: u64,
    size: Size,
    /// Counts the changes of size.
    sizes: u64,
}

/// Lets others capture again, also after a panic.
struct Turn<'a, S: Source>(&'a Hub<S>);

impl<S: Source> Drop for Turn<'_, S> {
    fn drop(&mut self) {
        lock(&self.0.state).busy = false;
        self.0.news.notify_all();
    }
}

/// How far one viewer has got.
#[derive(Clone, Copy, Default)]
struct Seen {
    number: u64,
    sizes: u64,
}

impl<S: Source> Hub<S> {
    fn new(source: S, size: Size) -> Self {
        Self {
            source: Mutex::new(Some(source)),
            state: Mutex::new(State {
                busy: false,
                broken: false,
                shut_out: false,
                newest: None,
                number: 0,
                size,
                sizes: 0,
            }),
            news: Condvar::new(),
            without_hdr: AtomicU32::new(0),
        }
    }

    /// The newest image if this viewer has not had it, or else the next one.
    fn next(&self, seen: &mut Seen, timeout: Duration) -> Result<Event<S::Frame>> {
        let start = Instant::now();
        let mut looked = false;
        loop {
            let mut state = lock(&self.state);
            loop {
                if state.broken {
                    return Err(MediaError::DisplayGone);
                }
                if state.sizes != seen.sizes {
                    seen.sizes = state.sizes;
                    return Ok(Event::Resized(state.size));
                }
                if state.number > seen.number
                    && let Some(frame) = &state.newest
                {
                    seen.number = state.number;
                    return Ok(Event::Frame(frame.clone()));
                }
                let left = timeout.saturating_sub(start.elapsed());
                // Even without any time, look once.
                if left.is_zero() && (looked || state.busy) {
                    return Ok(Event::Idle);
                }
                if !state.busy {
                    state.busy = true;
                    break;
                }
                state = self
                    .news
                    .wait_timeout(state, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            drop(state);
            looked = true;
            let turn = Turn(self);
            self.capture(timeout.saturating_sub(start.elapsed()))?;
            drop(turn);
        }
    }

    fn capture(&self, timeout: Duration) -> Result<()> {
        let mut source = lock(&self.source);
        let event = match source.as_mut() {
            Some(source) => {
                source.want_hdr(self.without_hdr.load(Relaxed) == 0);
                source.next(timeout)
            }
            None => Err(MediaError::DisplayGone),
        };
        lock(&self.state).shut_out = source.as_ref().is_some_and(S::is_shut_out);
        // An image that is no longer the newest is let go outside the lock.
        let _old;
        match event {
            Ok(Event::Idle) => {}
            Ok(Event::Frame(frame)) => {
                let mut state = lock(&self.state);
                _old = state.newest.replace(frame);
                state.number += 1;
            }
            Ok(Event::Resized(size)) => {
                let mut state = lock(&self.state);
                _old = state.newest.take();
                state.size = size;
                state.sizes += 1;
            }
            Err(error) => {
                // Windows gives the display to the next hub only once this capture is gone.
                *source = None;
                lock(&self.state).broken = true;
                return Err(error);
            }
        }
        Ok(())
    }
}

struct Screen {
    gpu: Gpu,
    refresh_hz: u32,
    hub: Hub<Capture>,
}

/// What a hub shows.
#[derive(Clone, Copy, PartialEq)]
enum Picture {
    Display([u16; 32]),
    Window(Window),
}

struct Known {
    picture: Picture,
    screen: Weak<Screen>,
}

/// Also held while a capture is opened or closed, so that two never overlap.
static SCREENS: Mutex<Vec<Known>> = Mutex::new(Vec::new());

/// One viewer's look at a display or a window.
pub struct View {
    /// `None` only while it is dropped.
    screen: Option<Arc<Screen>>,
    seen: Seen,
    size: Size,
    hdr: bool,
}

impl View {
    /// Joins those who already view `display`, or begins to capture it. Without `hdr`, frames that
    /// are HDR may still come for a moment, because the others could show it so far.
    pub fn of(display: &Display, hdr: bool) -> Result<Self> {
        Self::join(Picture::Display(display.name()), hdr, || {
            let gpu = Gpu::of(display)?;
            let capturer = Capturer::new(&gpu)?;
            let (size, hz) = (capturer.size(), capturer.refresh_hz());
            Ok((gpu, Capture::Display(capturer), size, hz))
        })
    }

    /// The same for a single window.
    pub fn of_window(window: Window) -> Result<Self> {
        Self::join(Picture::Window(window), false, || {
            let display = window.display().ok_or(MediaError::WindowGone)?;
            let gpu = Gpu::of(&display)?;
            let capturer = WindowCapturer::new(&gpu, window)?;
            let (size, hz) = (capturer.size(), capturer.refresh_hz());
            Ok((gpu, Capture::Window(capturer), size, hz))
        })
    }

    fn join(
        picture: Picture,
        hdr: bool,
        open: impl FnOnce() -> Result<(Gpu, Capture, Size, u32)>,
    ) -> Result<Self> {
        let mut screens = lock(&SCREENS);
        screens.retain(|known| known.screen.strong_count() > 0);
        let there = screens
            .iter()
            .filter(|known| known.picture == picture)
            .filter_map(|known| known.screen.upgrade())
            .find(|screen| !lock(&screen.hub.state).broken);
        let screen = match there {
            Some(screen) => screen,
            None => {
                let (gpu, capture, size, refresh_hz) = open()?;
                let screen = Arc::new(Screen {
                    refresh_hz: refresh_hz.max(1),
                    hub: Hub::new(capture, size),
                    gpu,
                });
                screens.push(Known {
                    picture,
                    screen: Arc::downgrade(&screen),
                });
                screen
            }
        };
        if !hdr {
            screen.hub.without_hdr.fetch_add(1, Relaxed);
        }
        let (size, sizes) = {
            let state = lock(&screen.hub.state);
            (state.size, state.sizes)
        };
        Ok(Self {
            screen: Some(screen),
            seen: Seen { number: 0, sizes },
            size,
            hdr,
        })
    }

    fn screen(&self) -> &Screen {
        self.screen.as_ref().expect("only `drop` takes it")
    }

    /// Everything that uses the images has to be on this one.
    pub fn gpu(&self) -> &Gpu {
        &self.screen().gpu
    }

    /// As it was when the capture began, rounded to whole hertz.
    pub fn refresh_hz(&self) -> u32 {
        self.screen().refresh_hz
    }

    /// Whether Windows denies access now, as while it is locked or asks for permission.
    pub fn is_shut_out(&self) -> bool {
        lock(&self.screen().hub.state).shut_out
    }

    /// Of the images that come next.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Like [`Capturer::next_frame`]. Who joins others gets their newest image at once.
    pub fn next_frame(&mut self, timeout: Duration) -> Result<CaptureEvent> {
        let first = self.seen.number == 0;
        let mut seen = self.seen;
        let event = self.screen().hub.next(&mut seen, timeout)?;
        self.seen = seen;
        Ok(match event {
            Event::Frame(mut frame) => {
                if first {
                    // It may have been on the screen for hours, which is no delay.
                    let now = clock::now();
                    if now.saturating_sub(frame.times.captured) > 20_000_000 {
                        frame.times = FrameTimes {
                            composed: now,
                            captured: now,
                            ..Default::default()
                        };
                    }
                }
                CaptureEvent::Frame(frame)
            }
            Event::Idle => CaptureEvent::Idle,
            Event::Resized(size) => {
                self.size = size;
                CaptureEvent::Resized(size)
            }
        })
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let _screens = lock(&SCREENS);
        if !self.hdr {
            self.screen().hub.without_hdr.fetch_sub(1, Relaxed);
        }
        self.screen = None;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
