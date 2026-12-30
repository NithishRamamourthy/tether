//! What the threads of one session share.

use crate::Options;
use media::hub::View;
use media::{Display, Window};
use net::DeviceId;
use net::media::MediaSender;
use proto::wire::Start;
use std::ops::Deref;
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
    /// Only this window.
    pub window: Option<Window>,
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
        Self {
            outgoing: Outgoing::new(start, sender),
            device,
            options,
            shown,
            same_machine,
            display: Mutex::default(),
        }
    }

    /// The pictures to stream.
    pub fn view(&self) -> media::Result<View> {
        match self.shown.window {
            Some(window) => View::of_window(window),
            None => View::of(&self.source()?),
        }
    }

    /// Where the picture is on the desktop.
    pub fn place(&self) -> Option<RECT> {
        match self.shown.window {
            Some(window) => window.exists().then(|| window.rect())?,
            None => self.source().ok()?.rect(),
        }
    }

    /// The display to stream.
    pub fn source(&self) -> media::Result<Display> {
        // Another viewer may have a stand-in, or leave with it. So ask each time.
        match self.shown.second.or_else(|| self.options.second.stand_in()) {
            Some(display) => Ok(display),
            None => Display::find(self.options.display),
        }
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
