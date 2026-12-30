//! What the threads of one session share.

use crate::Options;
use media::hub::View;
use media::{Display, Look, Window};
use net::DeviceId;
use net::media::MediaSender;
use proto::wire::{Control, Start};
use std::ops::Deref;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use stream::outgoing::Outgoing;
use windows::Win32::Foundation::RECT;

/// What the viewer looks at. Usually the display from the options.
#[derive(Clone, Copy, Default)]
pub struct Shown {
    /// The virtual display, if that is what the viewer shows.
    pub second: Option<Display>,
    /// A virtual display stands in for the real ones, to match this viewer's screen.
    pub stands_in: bool,
}

pub struct Shared {
    /// What is the same on every system.
    outgoing: Outgoing,
    pub device: DeviceId,
    pub options: Options,
    pub shown: Shown,
    /// The viewer runs here too, which happens only in tests.
    pub same_machine: bool,
    /// Where the captured display is on the desktop.
    pub display: Mutex<Option<RECT>>,
    /// The index of the display to stream, which the viewer can change.
    chosen: AtomicU32,
    /// Only this one, instead of a whole display.
    window: Mutex<Option<Window>>,
    /// What the viewer has asked for, and what turned out not to work here.
    look: Mutex<(Look, Look)>,
}

impl Deref for Shared {
    type Target = Outgoing;

    fn deref(&self) -> &Outgoing {
        &self.outgoing
    }
}

impl Shared {
    pub fn new(
        device: DeviceId,
        options: Options,
        shown: Shown,
        start: Start,
        sender: MediaSender,
        same_machine: bool,
    ) -> Self {
        let chosen = options.display.into();
        Self {
            outgoing: Outgoing::new(start, sender),
            device,
            options,
            shown,
            same_machine,
            display: Mutex::default(),
            chosen,
            window: Mutex::default(),
            look: Mutex::default(),
        }
    }

    /// The pictures to stream.
    pub fn view(&self, hdr: bool) -> media::Result<View> {
        match self.window() {
            Some(window) => View::of_window(window),
            None => View::of(&self.source()?, hdr),
        }
    }

    pub fn look(&self) -> Look {
        let (wanted, refused) = *lock(&self.look);
        Look {
            hdr: wanted.hdr && !refused.hdr,
            sharp: wanted.sharp && !refused.sharp,
        }
    }

    pub fn set_look(&self, wanted: Look) {
        lock(&self.look).0 = wanted;
    }

    /// The hardware cannot do this, so go on without.
    pub fn refuse_look(&self, look: Look) {
        let refused = &mut lock(&self.look).1;
        refused.hdr |= look.hdr;
        refused.sharp |= look.sharp;
    }

    /// Where the picture is on the desktop.
    pub fn place(&self) -> Option<RECT> {
        match self.window() {
            Some(window) => window.exists().then(|| window.rect())?,
            None => self.source().ok()?.rect(),
        }
    }

    pub fn window(&self) -> Option<Window> {
        *lock(&self.window)
    }

    /// Shows only the window in front from now on, or the whole display. Returns which it is.
    pub fn show_one_window(&self, on: bool) -> bool {
        let window = Window::in_front().filter(|_| on);
        *lock(&self.window) = window;
        window.is_some()
    }

    pub fn chosen(&self) -> u32 {
        self.chosen.load(Relaxed)
    }

    /// Shows another display from now on, if it is there.
    pub fn choose(&self, index: u8) {
        if self.displays().is_some() && Display::find(index.into()).is_ok() {
            *lock(&self.window) = None;
            self.chosen.store(index.into(), Relaxed);
        }
    }

    /// What the viewer can choose from. `None` if what it sees belongs to it alone.
    pub fn displays(&self) -> Option<Control> {
        if self.shown.second.is_some() || self.shown.stands_in {
            return None;
        }
        let size = |display: Display| {
            let rect = display.rect().unwrap_or_default();
            let side = |length: i32| length.clamp(0, u16::MAX.into()) as u16;
            (side(rect.right - rect.left), side(rect.bottom - rect.top))
        };
        let all = (0..Control::MAX_DISPLAYS as u32).map_while(|index| Display::find(index).ok());
        Some(Control::Displays {
            shown: self.chosen().try_into().ok()?,
            sizes: all.map(size).collect(),
        })
    }

    /// The display to stream.
    pub fn source(&self) -> media::Result<Display> {
        // Another viewer may have a stand-in, or leave with it. So ask each time.
        match self.shown.second.or_else(|| self.options.second.stand_in()) {
            Some(display) => Ok(display),
            None => Display::find(self.chosen()),
        }
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
