//! Where dragged files are let go to go along to the other computer. Windows lets nobody hand a
//! drag over, so they go to the clipboard, which both computers share, and are pasted there.
//!
//! It is shown while files are dragged against the edge between the two, and costs nothing else.

use crate::desk::{Desk, dpi, pointer};
use clipboard::drops;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{DragAcceptFiles, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// To the hidden window of the hook thread: the part of the edge and for whom, and the place on the
/// desktop.
pub const WM_FIELD: u32 = WM_APP + 2;
/// In units of 1/96 inch.
const SIZE: (f32, f32) = (280.0, 74.0);
const FAR: f32 = 60.0;
const LOOK: usize = 1;
const LOOK_MS: u32 = 100;
/// Windows tells about the files a little after the button is up: so many looks later at most.
const AFTER: u32 = 5;
/// Takes the mouse over once the other computer knows of the files.
const GO: usize = 2;
/// Not in the headers: carries the list of files from programs with fewer rights.
const WM_COPYGLOBALDATA: u32 = 0x49;

/// Whether files are dragged now. Windows then shows a picture of them, and none of text and of
/// windows.
pub fn is_dragging_files() -> bool {
    // SAFETY: plain calls. A window that has gone is not visible.
    unsafe { FindWindowW(w!("SysDragImage"), None) }
        .is_ok_and(|window| unsafe { IsWindowVisible(window) }.as_bool())
}

pub struct Field {
    window: HWND,
    words: RefCell<String>,
    /// The other computer, and which part of the edge it stands at.
    at: Cell<(u32, u16)>,
    /// Looks since the button was let go.
    waited: Cell<u32>,
}

impl Field {
    /// For a hidden window of the current thread, which gets the messages below.
    pub fn new(window: HWND) -> Self {
        let round = DWMWCP_ROUND;
        // SAFETY: a window of this thread, and a local of the stated size. Older Windows has no
        // round corners.
        unsafe {
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                size_of_val(&round) as u32,
            );
            DragAcceptFiles(window, true);
            // This process may have more rights than the program that the files come from.
            for message in [WM_DROPFILES, WM_COPYDATA, WM_COPYGLOBALDATA] {
                let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
            }
        }
        Self {
            window,
            words: RefCell::default(),
            at: Cell::default(),
            waited: Cell::new(0),
        }
    }

    pub fn is(&self, window: HWND) -> bool {
        self.window == window
    }

    /// Returns whether it was one of its messages.
    pub fn hears(&self, message: u32, wparam: WPARAM, lparam: LPARAM, desk: &Arc<Desk>) -> bool {
        match (message, wparam.0) {
            (WM_FIELD, packed) => {
                let to = (packed >> 16) as u32;
                let name: String = desk.name(to).chars().take(24).collect();
                self.words
                    .replace(format!("Let go here, then paste\non {name} with Ctrl+V"));
                self.show((to, packed as u16), place(lparam));
            }
            (WM_TIMER, LOOK) => self.look(),
            (WM_TIMER, GO) => {
                self.stop(GO);
                let (to, at) = self.at.get();
                desk.give(Some(to), at);
            }
            (WM_DROPFILES, dropped) => {
                self.hide();
                if drops::take(self.window, HDROP(dropped as *mut _)).is_ok() {
                    // SAFETY: our own window.
                    unsafe {
                        SetTimer(Some(self.window), GO, drops::HEARD.as_millis() as u32, None)
                    };
                }
            }
            (WM_PAINT, _) => self.paint(),
            _ => return false,
        }
        true
    }

    fn scaled(&self, size: f32, at: POINT) -> i32 {
        (size * dpi(at) / 96.0) as i32
    }

    fn show(&self, at: (u32, u16), near: POINT) {
        // SAFETY: plain calls with our own window and valid locals.
        unsafe {
            if IsWindowVisible(self.window).as_bool() {
                return;
            }
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromPoint(near, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            let size = (self.scaled(SIZE.0, near), self.scaled(SIZE.1, near));
            let (x, y) = corner(near, size, info.rcMonitor);
            self.at.set(at);
            self.waited.set(0);
            let how = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), x, y, size.0, size.1, how);
            SetTimer(Some(self.window), LOOK, LOOK_MS, None);
        }
    }

    /// Goes away once the pointer does, or once nothing is dragged any more.
    fn look(&self) {
        let mut place = RECT::default();
        // SAFETY: plain calls with our own window and a valid local.
        let is_held = unsafe {
            let _ = GetWindowRect(self.window, &mut place);
            [VK_LBUTTON, VK_RBUTTON]
                .iter()
                .any(|key| GetAsyncKeyState(key.0.into()) < 0)
        };
        self.waited
            .set(if is_held { 0 } else { self.waited.get() + 1 });
        let is_far = pointer().is_none_or(|at| distance(at, place) > self.scaled(FAR, at));
        if is_far || self.waited.get() > AFTER {
            self.hide();
        }
    }

    fn hide(&self) {
        self.stop(LOOK);
        // SAFETY: our own window.
        let _ = unsafe { ShowWindow(self.window, SW_HIDE) };
    }

    fn stop(&self, timer: usize) {
        // SAFETY: our own window.
        let _ = unsafe { KillTimer(Some(self.window), timer) };
    }

    fn paint(&self) {
        let mut paint = PAINTSTRUCT::default();
        let mut area = RECT::default();
        let mut words: Vec<u16> = self.words.borrow().encode_utf16().collect();
        // SAFETY: our own window, valid locals, and each object is deleted once it is unused.
        unsafe {
            let to = BeginPaint(self.window, &mut paint);
            let _ = GetClientRect(self.window, &mut area);
            let ground = CreateSolidBrush(COLORREF(0x2a_22_1e));
            FillRect(to, &area, ground);
            let height = (area.bottom as f32 * 0.22) as i32;
            let font = CreateFontW(
                -height,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let old = SelectObject(to, font.into());
            SetBkMode(to, TRANSPARENT);
            SetTextColor(to, COLORREF(0xff_ff_ff));
            let mut needed = area;
            let how = DT_CENTER | DT_NOPREFIX;
            let used = DrawTextW(to, &mut words, &mut needed, how | DT_CALCRECT);
            area.top = (area.bottom - used) / 2;
            DrawTextW(to, &mut words, &mut area, how);
            SelectObject(to, old);
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(ground.into());
            let _ = EndPaint(self.window, &paint);
        }
    }
}

/// Asks for the field, from any thread.
pub fn ask(desk: &Desk, to: u32, at: u16, near: POINT) {
    let place = (near.x as u32 & 0xffff) | (near.y as u32 & 0xffff) << 16;
    let window = HWND(desk.field.load(Relaxed) as *mut _);
    // SAFETY: plain values. A window that is gone makes it fail.
    let _ = unsafe {
        PostMessageW(
            Some(window),
            WM_FIELD,
            WPARAM((to as usize) << 16 | usize::from(at)),
            LPARAM(place as i32 as isize),
        )
    };
}

/// Desktops have at most 32768 pixels to each side.
fn place(packed: LPARAM) -> POINT {
    POINT {
        x: i32::from(packed.0 as i16),
        y: i32::from((packed.0 >> 16) as i16),
    }
}

/// Where a field of this size begins that lies around the pointer, but within the display.
fn corner(near: POINT, (width, height): (i32, i32), display: RECT) -> (i32, i32) {
    let fit = |middle: i32, size: i32, start: i32, end: i32| {
        (middle - size / 2).clamp(start, (end - size).max(start))
    };
    (
        fit(near.x, width, display.left, display.right),
        fit(near.y, height, display.top, display.bottom),
    )
}

/// How far a point is from a place. 0 inside.
fn distance(at: POINT, place: RECT) -> i32 {
    let across = (place.left - at.x).max(at.x - place.right + 1);
    across
        .max(place.top - at.y)
        .max(at.y - place.bottom + 1)
        .max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_field_stays_on_its_display() {
        let display = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let at = |x, y| corner(POINT { x, y }, (200, 80), display);
        assert_eq!(at(-1, 500), (-200, 460));
        assert_eq!(at(-1920, 0), (-1920, 0));
        assert_eq!(at(-1920, 1079), (-1920, 1000));
        let packed = (-1920i32 as u32 & 0xffff) | 1079 << 16;
        let back = place(LPARAM(packed as i32 as isize));
        assert_eq!((back.x, back.y), (-1920, 1079));
        let field = RECT {
            left: -200,
            top: 460,
            right: 0,
            bottom: 540,
        };
        assert_eq!(distance(POINT { x: -1, y: 500 }, field), 0);
        assert_eq!(distance(POINT { x: -250, y: 545 }, field), 50);
    }
}
