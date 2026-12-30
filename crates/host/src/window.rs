//! Showing one window instead of the whole screen, and letting the viewer use only that one.
//!
//! Windows has one pointer and one keyboard for the whole PC. So the window comes to the front
//! when the viewer does something, and before every click and key it is checked that the window
//! would really get it. Whatever would land in another window is dropped: the viewer was allowed
//! to use this one, and nothing else.

use media::Window;
use proto::wire::InputEvent;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GA_ROOTOWNER, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetWindowThreadProcessId, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    WindowFromPoint,
};

/// Windows may refuse for a while, so do not insist with every movement.
const AGAIN: Duration = Duration::from_millis(200);

const CTRL: u8 = 0x1d;
const ALT: u8 = 0x38;
const ESC: u8 = 0x01;
const TAB: u8 = 0x0f;
const F4: u8 = 0x3e;
const DELETE: u8 = 0x53;
/// The two Windows keys, the context menu key's neighbours. All are extended.
const WIN: [u8; 2] = [0x5b, 0x5c];
/// Power, sleep and wake keys. All are extended.
const POWER: [u8; 3] = [0x5e, 0x5f, 0x63];

/// One window for a session of a device that may see and use it.
#[derive(Clone, Copy, Debug)]
pub struct WindowShare {
    pub window: Window,
    /// All that this PC plays, not only this program's sound.
    pub sound: bool,
}

/// Keeps the viewer's input within the window. For the thread that injects it.
pub struct Gate {
    window: Window,
    held: Held,
    /// Where the pointer was put last. Windows moves it a little later.
    at: Option<POINT>,
    asked: Option<Instant>,
}

/// The keys that turn others into shortcuts of Windows itself.
#[derive(Default)]
struct Held {
    ctrl: u8,
    alt: u8,
}

impl Held {
    /// Whether the event stays within a program. Others open the Start menu, change the program
    /// or turn the PC off.
    fn stays(&mut self, event: InputEvent) -> bool {
        let InputEvent::Key {
            scan,
            extended,
            down,
        } = event
        else {
            return !matches!(
                event,
                InputEvent::Pad { .. }
                    | InputEvent::Touch { .. }
                    | InputEvent::Pen(_)
                    | InputEvent::PenAt { .. }
            );
        };
        let side = 1 << u8::from(extended);
        let set = |keys: &mut u8| {
            if down {
                *keys |= side;
            } else {
                *keys &= !side;
            }
        };
        match scan {
            CTRL => set(&mut self.ctrl),
            ALT => set(&mut self.alt),
            _ => {}
        }
        if !down {
            // Letting go does no harm, and holding on would.
            return true;
        }
        let (ctrl, alt) = (self.ctrl != 0, self.alt != 0);
        !(extended && (WIN.contains(&scan) || POWER.contains(&scan))
            || scan == ESC && (ctrl || alt)
            || scan == TAB && alt
            || scan == F4 && alt
            || scan == DELETE && ctrl && alt)
    }
}

impl Gate {
    pub fn new(window: Window) -> Self {
        Self {
            window,
            held: Held::default(),
            at: None,
            asked: None,
        }
    }

    /// Whether the event may be injected now. `rect` is where the window is.
    pub fn lets(&mut self, event: InputEvent, rect: RECT) -> bool {
        if !self.held.stays(event) {
            return false;
        }
        match event {
            InputEvent::MoveTo { x, y } => {
                self.at = Some(point_in(x, y, rect));
                self.is_in_front()
            }
            InputEvent::MoveBy { .. } => {
                self.at = None;
                self.is_in_front()
            }
            InputEvent::Button { down: true, .. } | InputEvent::Wheel { .. } => {
                self.is_in_front() && self.is_under_pointer()
            }
            InputEvent::Key { down: true, .. } | InputEvent::Text(_) => self.is_in_front(),
            InputEvent::Button { .. } | InputEvent::Key { .. } | InputEvent::ReleaseAll => true,
            InputEvent::Pad { .. }
            | InputEvent::Touch { .. }
            | InputEvent::Pen(_)
            | InputEvent::PenAt { .. } => false,
        }
    }

    /// Brings the window to the front if it is not.
    fn is_in_front(&mut self) -> bool {
        let owns_front = |gate: &Self| {
            // SAFETY: a plain call.
            gate.owns(unsafe { GetForegroundWindow() })
        };
        if owns_front(self) {
            return true;
        }
        if self.asked.is_some_and(|at| at.elapsed() < AGAIN) {
            return false;
        }
        self.asked = Some(Instant::now());
        bring_to_front(self.window.handle());
        owns_front(self)
    }

    /// The window itself, or a dialog that belongs to it.
    fn owns(&self, other: HWND) -> bool {
        // SAFETY: a plain call. Windows checks the handle.
        !other.is_invalid() && unsafe { GetAncestor(other, GA_ROOTOWNER) } == self.window.handle()
    }

    fn is_under_pointer(&self) -> bool {
        let at = self.at.or_else(|| {
            let mut point = POINT::default();
            // SAFETY: a valid local.
            unsafe { GetCursorPos(&mut point) }.ok().map(|()| point)
        });
        // SAFETY: a plain call.
        at.is_some_and(|at| self.takes(unsafe { WindowFromPoint(at) }))
    }

    /// Like [`Gate::owns`], or one of its menus. They have no owner.
    fn takes(&self, other: HWND) -> bool {
        if self.owns(other) {
            return true;
        }
        let mut name = [0; 32];
        // SAFETY: a buffer that states its size. Windows checks the handle.
        let len = unsafe { GetClassNameW(other, &mut name) };
        let same = process_of(other) == process_of(self.window.handle());
        let name = String::from_utf16_lossy(&name[..len.max(0) as usize]);
        same && matches!(name.as_str(), "#32768" | "ComboLBox")
    }
}

/// The same pixel as `input::Injector` chooses.
fn point_in(x: u16, y: u16, rect: RECT) -> POINT {
    let pixel = |at: u16, start: i32, end: i32| {
        let last = i64::from((end - start - 1).max(0));
        start + ((i64::from(at) * last + 32767) / 65535) as i32
    };
    POINT {
        x: pixel(x, rect.left, rect.right),
        y: pixel(y, rect.top, rect.bottom),
    }
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: a valid local. Windows checks the handle.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Windows lets only the program in front give that place away. Sharing its input for a moment
/// makes this thread a part of it.
fn bring_to_front(window: HWND) {
    // SAFETY: plain calls. Windows checks the handles, and the threads are separated again.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let own = GetCurrentThreadId();
        let shared = front != 0 && front != own && AttachThreadInput(own, front, true).as_bool();
        let _ = BringWindowToTop(window);
        let _ = SetForegroundWindow(window);
        if shared {
            let _ = AttachThreadInput(own, front, false);
        }
    }
}

/// A minimized window draws nothing, so there would be no picture. It stays behind the others.
pub fn restore(window: Window) {
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE;
    // SAFETY: plain calls. Windows checks the handle.
    unsafe {
        if IsIconic(window.handle()).as_bool() {
            let _ = ShowWindow(window.handle(), SW_SHOWNOACTIVATE);
        }
    }
}

#[cfg(test)]
mod tests;
