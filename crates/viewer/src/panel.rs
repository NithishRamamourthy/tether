//! The panel over the video, with measurements and a few buttons.
//!
//! ```text
//! window thread:  opens and closes it, and finds out what the mouse is over
//! panel thread:   measures and draws, a picture at a time (asleep while the panel is closed)
//! render thread:  draws the newest picture over the video
//! ```
//!
//! Nothing here makes the render thread wait. Without a new picture it uses the one it has.

use crate::paint::{Artist, Content};
use crate::{Result, lock, window};
use media::overlay::Overlay;
use media::{Gpu, Size};
use std::sync::atomic::{AtomicU64, Ordering::Acquire, Ordering::Release};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

const INTERVAL: Duration = Duration::from_secs(1);
/// So that the panel does not stay empty for long after it opens.
const FIRST_INTERVAL: Duration = Duration::from_millis(300);

/// Sizes are in units of 1/96 inch, as Windows counts them, and scaled to the display.
pub(crate) const WIDTH: f32 = 300.0;
pub(crate) const HEIGHT: f32 = 350.0;
pub(crate) const PADDING: f32 = 16.0;
const MARGIN: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// Full screen, or a window if it is that already.
    Fullscreen,
    Stop,
    /// Give the user this machine back, but stay connected.
    Pause,
}

pub(crate) const BUTTONS: [(Button, Rect); 3] = {
    let (top, bottom) = (HEIGHT - PADDING - 44.0, HEIGHT - PADDING);
    let middle = WIDTH / 2.0;
    [
        (
            Button::Pause,
            Rect {
                left: PADDING,
                top: top - 52.0,
                right: WIDTH - PADDING,
                bottom: bottom - 52.0,
            },
        ),
        (
            Button::Fullscreen,
            Rect {
                left: PADDING,
                top,
                right: middle - 4.0,
                bottom,
            },
        ),
        (
            Button::Stop,
            Rect {
                left: middle + 4.0,
                top,
                right: WIDTH - PADDING,
                bottom,
            },
        ),
    ]
};

/// Where the panel is in the window, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub scale: f32,
    pub at: (u32, u32),
    pub size: Size,
}

/// In the top left corner. In a small window the panel shrinks, so that its buttons stay in
/// reach. `None` if there is no room at all, as in a minimised window.
pub(crate) fn place(client: Size, dpi: u32) -> Option<Place> {
    let scale = (dpi.max(96) as f32 / 96.0)
        .min(client.width as f32 / (WIDTH + 2.0 * MARGIN))
        .min(client.height as f32 / (HEIGHT + 2.0 * MARGIN));
    let pixels = |length: f32| (length * scale) as u32;
    let size = Size {
        width: pixels(WIDTH),
        height: pixels(HEIGHT),
    };
    let edge = pixels(MARGIN);
    (size.width > 0 && size.height > 0).then_some(Place {
        scale,
        at: (edge, edge),
        size,
    })
}

impl Place {
    pub(crate) fn of(window: HWND) -> Option<Self> {
        let mut client = RECT::default();
        // SAFETY: plain calls with a valid local; a window that is gone is an error.
        let dpi = unsafe {
            GetClientRect(window, &mut client).ok()?;
            GetDpiForWindow(window)
        };
        let client = Size {
            width: client.right.max(0) as u32,
            height: client.bottom.max(0) as u32,
        };
        place(client, dpi)
    }

    /// Whether a point in the window is on the panel, and on which button.
    pub(crate) fn hit(&self, x: i32, y: i32) -> (bool, Option<Button>) {
        let unscaled = |at: i32, edge: u32| (at as f32 + 0.5 - edge as f32) / self.scale;
        let (x, y) = (unscaled(x, self.at.0), unscaled(y, self.at.1));
        let inside = |r: &Rect| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
        let whole = Rect {
            left: 0.0,
            top: 0.0,
            right: WIDTH,
            bottom: HEIGHT,
        };
        let button = BUTTONS.iter().find(|(_, rect)| inside(rect));
        (inside(&whole), button.map(|(button, _)| *button))
    }
}

/// Whether the panel is open, and why the mouse is or is not on this machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Opened {
    #[default]
    No,
    /// Only to look at. Keyboard and mouse stay where they were.
    Quietly,
    /// Together with the mouse. `take_back` says that the host had it before.
    WithMouse { take_back: bool },
}

impl Opened {
    /// What the shortcut does: opening the panel gives the mouse to this machine, and closing
    /// it restores what was. Takes and returns also whether input goes to the host.
    pub fn toggled(self, taken: bool) -> (Self, bool) {
        match self {
            Self::No => (Self::WithMouse { take_back: taken }, false),
            Self::Quietly => (Self::No, taken),
            Self::WithMouse { take_back } => (Self::No, taken || take_back),
        }
    }
}

/// What the panel tells. Without a value, nothing could be measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Numbers {
    /// Encoding, network, decoding, display, and all together; medians in milliseconds.
    pub delays: [Option<f64>; 5],
    pub fps: Option<f64>,
    pub mbps: Option<f64>,
    pub lost_percent: Option<f64>,
    pub longest_freeze_ms: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Wanted {
    open: bool,
    buttons: bool,
    hovered: Option<Button>,
    /// The window has changed.
    outdated: bool,
    stop: bool,
}

/// What the threads share.
#[derive(Default)]
pub struct Panel {
    wanted: Mutex<Wanted>,
    changed: Condvar,
    picture: Mutex<Option<Overlay>>,
    /// Counts the pictures, so that the render thread needs no lock to see that nothing is new.
    count: AtomicU64,
}

impl Panel {
    /// `buttons` says whether the mouse can reach them.
    pub fn set(&self, open: bool, buttons: bool, hovered: Option<Button>) {
        let mut wanted = lock(&self.wanted);
        let new = Wanted {
            open,
            buttons,
            hovered,
            // Closing took the picture away, even if the panel thread has not noticed.
            outdated: wanted.outdated || open && !wanted.open,
            ..*wanted
        };
        if *wanted == new {
            return;
        }
        let closed = wanted.open && !open;
        *wanted = new;
        if closed {
            self.publish(None);
        }
        self.changed.notify_one();
    }

    /// The window has another size or is on another display.
    pub(crate) fn window_changed(&self) {
        let mut wanted = lock(&self.wanted);
        if wanted.open {
            wanted.outdated = true;
            self.changed.notify_one();
        }
    }

    fn publish(&self, picture: Option<Overlay>) {
        let old = std::mem::replace(&mut *lock(&self.picture), picture);
        self.count.fetch_add(1, Release);
        // Released only here, outside the lock.
        drop(old);
    }

    /// Whether [`Latest::overlay`] changed.
    pub fn update(&self, latest: &mut Latest) -> bool {
        let count = self.count.load(Acquire);
        if count == latest.count {
            return false;
        }
        latest.count = count;
        latest.overlay = lock(&self.picture).clone();
        true
    }
}

/// The picture that the render thread uses.
#[derive(Default)]
pub struct Latest {
    pub overlay: Option<Overlay>,
    count: u64,
}

/// Draws the panel on its own thread until it is dropped.
pub struct Painter {
    panel: Arc<Panel>,
    thread: Option<JoinHandle<()>>,
}

impl Painter {
    /// `gpu` is the one that shows the video in `window`. `measure` is called when the panel
    /// opens and then for each interval, and with `false` when the panel closes.
    pub fn start(
        gpu: &Gpu,
        window: isize,
        panel: Arc<Panel>,
        measure: impl FnMut(bool) -> Numbers + Send + 'static,
    ) -> Result<Self> {
        let thread = std::thread::Builder::new().name("panel".into()).spawn({
            let (gpu, panel) = (gpu.clone(), panel.clone());
            move || run(&gpu, HWND(window as *mut _), &panel, measure)
        })?;
        Ok(Self {
            panel,
            thread: Some(thread),
        })
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        lock(&self.panel.wanted).stop = true;
        self.panel.changed.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(gpu: &Gpu, window: HWND, panel: &Panel, mut measure: impl FnMut(bool) -> Numbers) {
    // Made when it is first needed. If that or drawing fails, the next interval tries again.
    let mut artist = None;
    loop {
        let wanted = panel
            .changed
            .wait_while(lock(&panel.wanted), |w| !w.open && !w.stop)
            .unwrap_or_else(PoisonError::into_inner);
        if wanted.stop {
            return;
        }
        drop(wanted);
        let mut numbers = measure(true);
        let mut due = Instant::now() + FIRST_INTERVAL;
        loop {
            let wanted = {
                let mut wanted = lock(&panel.wanted);
                wanted.outdated = false;
                *wanted
            };
            if wanted.stop || !wanted.open {
                break;
            }
            let picture = draw(gpu, window, &mut artist, &numbers, wanted);
            let mut now = lock(&panel.wanted);
            // It may have been closed meanwhile.
            if now.open
                && let Ok(picture) = picture
            {
                panel.publish(picture);
            }
            // Whatever changed while drawing needs another picture at once.
            while *now == wanted {
                let left = due.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                now = panel
                    .changed
                    .wait_timeout(now, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            drop(now);
            if Instant::now() >= due {
                numbers = measure(true);
                due = Instant::now() + INTERVAL;
            }
        }
        measure(false);
    }
}

/// `None` if the window has no room for it.
fn draw(
    gpu: &Gpu,
    window: HWND,
    artist: &mut Option<Artist>,
    numbers: &Numbers,
    wanted: Wanted,
) -> Result<Option<Overlay>> {
    let Some(place) = Place::of(window) else {
        return Ok(None);
    };
    let artist = match artist {
        Some(artist) => artist,
        None => artist.insert(Artist::new()?),
    };
    let content = Content {
        numbers,
        buttons: wanted.buttons,
        hovered: wanted.hovered,
        fullscreen: window::is_fullscreen(window),
    };
    let pixels = artist.draw(&place, &content)?;
    Ok(Some(Overlay::new(gpu, &pixels, place.size, place.at)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use media::present::{PresentMode, Presenter};
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use windows::Win32::UI::WindowsAndMessaging::*;

    fn size(width: u32, height: u32) -> Size {
        Size { width, height }
    }

    #[test]
    fn it_fits_into_every_window() {
        let full = place(size(2880, 1800), 192).unwrap();
        assert_eq!((full.at, full.size), ((32, 32), size(600, 700)));
        for (width, height) in [(1280, 720), (333, 911), (801, 99), (40, 40), (7680, 4320)] {
            for dpi in [0, 96, 120, 288] {
                let place = place(size(width, height), dpi).unwrap();
                assert!(place.at.0 + place.size.width <= width, "{place:?}");
                assert!(place.at.1 + place.size.height <= height, "{place:?}");
            }
        }
        assert!(place(size(0, 0), 96).is_none());
        assert!(place(size(1, 900), 96).is_none());
    }

    #[test]
    fn clicks_find_the_buttons_at_every_scale() {
        for (client, dpi) in [
            (size(2880, 1800), 192),
            (size(1500, 901), 120),
            (size(200, 180), 96),
        ] {
            let place = place(client, dpi).unwrap();
            for (button, rect) in BUTTONS {
                let pixel = |at: f32, edge: u32| edge as i32 + (at * place.scale) as i32;
                let (x, y) = (
                    (rect.left + rect.right) / 2.0,
                    (rect.top + rect.bottom) / 2.0,
                );
                let hit = place.hit(pixel(x, place.at.0), pixel(y, place.at.1));
                assert_eq!(hit, (true, Some(button)));
            }
            let (left, top) = (place.at.0 as i32, place.at.1 as i32);
            assert_eq!(place.hit(left, top), (true, None));
            assert_eq!(place.hit(left - 1, top), (false, None));
            assert_eq!(
                place.hit(left + place.size.width as i32 + 1, top + 9),
                (false, None)
            );
            assert_eq!(place.hit(-5, i32::MAX), (false, None));
        }
    }

    #[test]
    fn closing_restores_who_had_the_mouse() {
        for taken in [true, false] {
            let (open, during) = Opened::No.toggled(taken);
            assert_eq!(open, Opened::WithMouse { take_back: taken });
            assert!(!during);
            assert_eq!(open.toggled(during), (Opened::No, taken));
            // Opened from the start, it never changes who has the mouse.
            assert_eq!(Opened::Quietly.toggled(taken), (Opened::No, taken));
        }
    }

    /// A small window that never takes the focus.
    fn window(visible: bool) -> HWND {
        let style = if visible {
            WS_POPUP | WS_VISIBLE
        } else {
            WS_POPUP
        };
        // SAFETY: "STATIC" is a built-in window class, so no procedure of ours is involved.
        unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                windows::core::w!("STATIC"),
                None,
                style,
                0,
                0,
                700,
                700,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap()
    }

    fn close(window: HWND) {
        // SAFETY: a live window of this thread that nothing uses any more.
        unsafe { DestroyWindow(window) }.unwrap();
    }

    fn wait_for(panel: &Panel, latest: &mut Latest) {
        let limit = Instant::now() + Duration::from_secs(5);
        while !panel.update(latest) {
            assert!(Instant::now() < limit, "no new picture");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn it_refreshes_by_itself_and_sleeps_when_closed() {
        let gpu = Gpu::for_display(0).unwrap();
        let window = window(false);
        let panel = Arc::new(Panel::default());
        let (calls, closed) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let painter = Painter::start(&gpu, window.0 as isize, panel.clone(), {
            let (calls, closed) = (calls.clone(), closed.clone());
            move |open| {
                if open { &calls } else { &closed }.fetch_add(1, Relaxed);
                Numbers::default()
            }
        })
        .unwrap();
        let mut latest = Latest::default();
        std::thread::sleep(Duration::from_millis(50));
        assert!(!panel.update(&mut latest));
        assert_eq!(calls.load(Relaxed), 0);

        panel.set(true, true, None);
        wait_for(&panel, &mut latest);
        assert!(latest.overlay.is_some());
        // No video and no input is involved in this one.
        wait_for(&panel, &mut latest);
        assert_eq!(calls.load(Relaxed), 2);
        panel.window_changed();
        wait_for(&panel, &mut latest);
        panel.set(true, true, Some(Button::Stop));
        wait_for(&panel, &mut latest);

        panel.set(false, true, None);
        assert!(panel.update(&mut latest));
        assert!(latest.overlay.is_none());
        std::thread::sleep(Duration::from_millis(1100));
        assert!(!panel.update(&mut latest));
        assert_eq!(closed.load(Relaxed), 1);
        assert!(calls.load(Relaxed) <= 3);
        drop(painter);
        close(window);
    }

    /// Prints what the render thread pays per frame. The window is visible, since Windows
    /// treats hidden ones differently.
    #[test]
    #[ignore = "opens a small window for some seconds and measures"]
    fn cost_per_frame() {
        const FRAMES: usize = 500;
        // Without this, Windows pretends that the display is small.
        media::process::prepare().unwrap();
        let gpu = Gpu::for_display(0).unwrap();
        let window = window(true);
        let mut presenter = Presenter::new(&gpu, window, PresentMode::Immediate).unwrap();
        let panel = Arc::new(Panel::default());
        let painter = Painter::start(&gpu, window.0 as isize, panel.clone(), |_| {
            Numbers::default()
        });
        let mut latest = Latest::default();
        for (name, open, change) in [
            ("hidden", false, false),
            ("shown", true, false),
            ("shown, redrawn all the time", true, true),
            ("hidden again", false, false),
        ] {
            panel.set(open, true, None);
            if open {
                wait_for(&panel, &mut latest);
            }
            let (mut before, mut after) = (Vec::new(), Vec::new());
            for frame in 0..FRAMES {
                if change {
                    let hovered = (frame % 2 == 0).then_some(Button::Stop);
                    panel.set(open, true, hovered);
                }
                gpu.wait_idle().unwrap();
                let start = media::clock::now();
                panel.update(&mut latest);
                presenter
                    .present_with(None, latest.overlay.as_ref())
                    .unwrap();
                let returned = media::clock::now();
                before.push(returned - start);
                after.push(gpu.wait_idle().unwrap() - start);
                std::thread::sleep(Duration::from_millis(2));
            }
            for (what, times) in [("returned", &mut before), ("GPU done", &mut after)] {
                times.sort_unstable();
                let ms = |percent: usize| times[(FRAMES - 1) * percent / 100] as f64 / 1e6;
                println!(
                    "{name:<28} {what}: {:.3} ms median, {:.3} p95, {:.3} p99",
                    ms(50),
                    ms(95),
                    ms(99)
                );
            }
        }
        drop((painter, presenter, latest));
        close(window);
    }
}
