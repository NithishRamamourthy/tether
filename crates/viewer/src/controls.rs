//! Takes the keyboard and mouse while the stream window is in front, and sends them to the host.
//!
//! The pointer has two modes. Normally the local pointer moves freely and the host's follows it
//! to the same place. When a program on the host hides its pointer, as games do, only the raw
//! movements count, and the local pointer is hidden and held in place.
//!
//! As a second monitor, it starts the other way round: the host's own mouse is in use, and the
//! local pointer is moved to where the host's is. That is faster than drawing one.

use crate::window::{self, Window};
use crate::{Viewer, lock};
use input::{TAG, keys};
use media::Size;
use media::present::fit;
use proto::wire::{CursorState, InputEvent, MouseButton};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const FOCUS_TIMER: usize = 1;
/// In milliseconds.
const FOCUS_INTERVAL: u32 = 100;

thread_local! {
    /// The window procedure and the hook get no pointer of ours, but both run on this thread.
    static CONTROLS: RefCell<Option<Rc<Controls>>> = const { RefCell::new(None) };
}

fn controls() -> Option<Rc<Controls>> {
    CONTROLS.with_borrow(Clone::clone)
}

/// Windows calls back in the middle of other calls, so everything that changes is a `Cell`.
struct Controls {
    viewer: Arc<Viewer>,
    window: HWND,
    focused: Cell<bool>,
    /// Set while the window has the focus.
    hook: Cell<Option<HHOOK>>,
    /// Whether input goes to the host. The user can turn it off.
    taken: Cell<bool>,
    relative: Cell<bool>,
    /// Which of Ctrl, Alt and Shift are held, left and right apart.
    modifiers: Cell<u8>,
    buttons: Cell<u32>,
    last_position: Cell<Option<(u16, u16)>>,
}

/// Gives the keyboard and mouse back when dropped.
pub struct Attached;

impl Drop for Attached {
    fn drop(&mut self) {
        if let Some(controls) = CONTROLS.take() {
            controls.focus(false);
        }
    }
}

/// Call on the window's thread.
pub fn attach(viewer: Arc<Viewer>, window: &Window) -> Attached {
    let controls = Rc::new(Controls {
        taken: Cell::new(!viewer.options.view_only && !viewer.options.second_monitor),
        viewer,
        window: window.handle(),
        focused: Cell::default(),
        hook: Cell::default(),
        relative: Cell::default(),
        modifiers: Cell::default(),
        buttons: Cell::default(),
        last_position: Cell::default(),
    });
    CONTROLS.set(Some(controls.clone()));
    // SAFETY: a timer for a window of this thread. It ends with the window.
    unsafe { SetTimer(Some(controls.window), FOCUS_TIMER, FOCUS_INTERVAL, None) };
    let device = RAWINPUTDEVICE {
        // Generic desktop controls, mouse.
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: RAWINPUTDEVICE_FLAGS(0),
        hwndTarget: controls.window,
    };
    // SAFETY: one valid structure of the stated size, for a window of this thread. Without it,
    // only the relative mode is missing.
    let _ = unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) };
    controls.check_focus();
    Attached
}

/// Follows a change of [`Viewer::host_cursor`].
pub fn cursor_changed() {
    if let Some(controls) = controls() {
        controls.update_mode();
    }
}

/// Returns `None` for messages that need the usual treatment.
pub fn handle(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let controls = controls()?;
    match message {
        WM_ACTIVATE | WM_SETFOCUS | WM_KILLFOCUS => {
            controls.check_focus();
            return None;
        }
        WM_TIMER if wparam.0 == FOCUS_TIMER => controls.check_focus(),
        WM_SIZE | WM_MOVE => {
            controls.hold_pointer();
            return None;
        }
        WM_SETCURSOR
            if low(lparam.0) == HTCLIENT as u16 && (controls.taken.get() || controls.follows()) =>
        {
            let shapes = lock(&controls.viewer.shapes);
            let cursor = *lock(&controls.viewer.host_cursor);
            let elsewhere = cursor.is_some_and(|c| !c.visible || !c.inside);
            let image = if controls.relative.get() || controls.follows() && elsewhere {
                None
            } else {
                let id = cursor.map(|c| c.shape);
                // Until the image has arrived, show the usual arrow.
                Some(id.and_then(|id| shapes.get(&id))?.handle())
            };
            // SAFETY: the image cannot be destroyed while `shapes` is locked.
            unsafe { SetCursor(image) };
            return Some(LRESULT(1));
        }
        WM_INPUT => {
            controls.raw(HRAWINPUT(lparam.0 as *mut _));
            return None; // Windows has to clean up.
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP | WM_MOUSEWHEEL
        | WM_MOUSEHWHEEL => {
            // SAFETY: a plain call.
            if unsafe { GetMessageExtraInfo() }.0 as usize == TAG {
                return Some(LRESULT(0));
            }
            controls.mouse(message, wparam, lparam);
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

fn low(value: isize) -> u16 {
    value as u16
}

fn high(value: isize) -> u16 {
    (value >> 16) as u16
}

fn at_window(point: POINT) -> HWND {
    // SAFETY: a plain call.
    unsafe { WindowFromPoint(point) }
}

impl Controls {
    fn send(&self, event: InputEvent) {
        if self.taken.get()
            && let Some(link) = self.viewer.link()
        {
            link.input(event);
        }
    }

    /// Messages alone are not enough: a window that opens behind others is told that it has the
    /// focus, and hears nothing more when it later comes to the front.
    fn check_focus(&self) {
        // SAFETY: plain calls.
        let in_front =
            unsafe { GetForegroundWindow() == self.window && !IsIconic(self.window).as_bool() };
        if in_front != self.focused.get() {
            self.focus(in_front);
        }
    }

    /// The hook exists only while the window is in front, since it slows down all typing.
    fn focus(&self, focused: bool) {
        self.focused.set(focused);
        if let Some(hook) = self.hook.take() {
            // SAFETY: our own hook, removed once.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        self.modifiers.set(0);
        if focused {
            // SAFETY: the procedure is static and runs on this thread. Without the hook, only
            // the keyboard is missing.
            self.hook
                .set(unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0) }.ok());
        } else {
            self.send(InputEvent::ReleaseAll);
            self.buttons.set(0);
        }
        self.update_mode();
    }

    /// Whether the local pointer goes where the host's mouse moves it.
    fn follows(&self) -> bool {
        self.viewer.options.second_monitor && !self.taken.get()
    }

    fn follow(&self, cursor: CursorState) {
        if !cursor.visible || !cursor.inside {
            return;
        }
        let Some(target) = self.point_of(cursor.x, cursor.y) else {
            return;
        };
        let mut at = POINT::default();
        // SAFETY: plain calls with a valid local. The pointer stays out of the way of someone who
        // uses other windows on this machine.
        unsafe {
            if at_window(target) == self.window
                && GetCursorPos(&mut at).is_ok()
                && at != target
                && (self.focused.get() || at_window(at) == self.window)
            {
                let _ = SetCursorPos(target.x, target.y);
            }
        }
    }

    fn toggle_taken(&self) {
        self.send(InputEvent::ReleaseAll);
        self.taken.set(!self.taken.get());
        self.update_mode();
    }

    /// Chooses the pointer's mode.
    fn update_mode(&self) {
        let cursor = *lock(&self.viewer.host_cursor);
        let relative = self.taken.get() && self.focused.get() && cursor.is_some_and(|c| !c.visible);
        if self.relative.replace(relative) != relative {
            if relative {
                self.hold_pointer();
            } else {
                // SAFETY: a plain call.
                let _ = unsafe { ClipCursor(None) };
                if self.focused.get()
                    && let Some(cursor) = cursor
                {
                    // Continue where the host's pointer is.
                    self.place_pointer(cursor.x, cursor.y);
                }
            }
        }
        if self.follows()
            && let Some(cursor) = cursor
        {
            self.follow(cursor);
        }
        // Makes Windows ask for the pointer's image again.
        // SAFETY: plain calls with a valid local.
        unsafe {
            let mut at = POINT::default();
            if GetCursorPos(&mut at).is_ok() && at_window(at) == self.window {
                let lparam = LPARAM(HTCLIENT as isize | (WM_MOUSEMOVE as isize) << 16);
                SendMessageW(
                    self.window,
                    WM_SETCURSOR,
                    Some(WPARAM(self.window.0 as usize)),
                    Some(lparam),
                );
            }
        }
    }

    /// Where the picture is in the window, or `None` before the first one.
    fn picture(&self) -> Option<(u32, u32, Size)> {
        let picture = *lock(&self.viewer.picture);
        let mut client = RECT::default();
        // SAFETY: a window of this thread and a valid local.
        unsafe { GetClientRect(self.window, &mut client) }.ok()?;
        let client = Size {
            width: client.right.max(0) as u32,
            height: client.bottom.max(0) as u32,
        };
        (picture.width > 0 && client.width > 0 && client.height > 0).then(|| fit(picture, client))
    }

    fn on_screen(&self, x: i32, y: i32) -> POINT {
        let mut point = POINT { x, y };
        // SAFETY: a window of this thread and a valid local.
        let _ = unsafe { ClientToScreen(self.window, &mut point) };
        point
    }

    /// In relative mode, keeps the pointer where clicks cannot leave the window.
    fn hold_pointer(&self) {
        let mut client = RECT::default();
        // SAFETY: a window of this thread and a valid local.
        if !self.relative.get() || unsafe { GetClientRect(self.window, &mut client) }.is_err() {
            return;
        }
        let centre = self.on_screen(client.right / 2, client.bottom / 2);
        let rect = RECT {
            left: centre.x,
            top: centre.y,
            right: centre.x + 1,
            bottom: centre.y + 1,
        };
        // SAFETY: a valid local.
        let _ = unsafe { ClipCursor(Some(&rect)) };
    }

    /// The point on the screen for a position in the picture.
    fn point_of(&self, x: u16, y: u16) -> Option<POINT> {
        let (left, top, size) = self.picture()?;
        let pixel = |start: u32, at: u16, size: u32| {
            (start + (u32::from(at) * size.saturating_sub(1) + 32767) / 65535) as i32
        };
        Some(self.on_screen(pixel(left, x, size.width), pixel(top, y, size.height)))
    }

    fn place_pointer(&self, x: u16, y: u16) {
        let Some(point) = self.point_of(x, y) else {
            return;
        };
        // The host's pointer is there already, so do not send it.
        self.last_position.set(self.position(point));
        // SAFETY: a plain call.
        let _ = unsafe { SetCursorPos(point.x, point.y) };
    }

    /// Position in the picture of a point on the screen.
    fn position(&self, point: POINT) -> Option<(u16, u16)> {
        let origin = self.on_screen(0, 0);
        self.position_in_window(point.x - origin.x, point.y - origin.y)
    }

    fn position_in_window(&self, x: i32, y: i32) -> Option<(u16, u16)> {
        let (left, top, size) = self.picture()?;
        let scale = |at: i32, start: u32, size: u32| {
            let last = i64::from(size.saturating_sub(1).max(1));
            let at = (i64::from(at) - i64::from(start)).clamp(0, last);
            ((at * 65535 + last / 2) / last) as u16
        };
        Some((scale(x, left, size.width), scale(y, top, size.height)))
    }

    fn mouse(&self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        let which = match high(wparam.0 as isize) {
            XBUTTON1 => MouseButton::Back,
            _ => MouseButton::Forward,
        };
        let (button, down) = match message {
            WM_LBUTTONDOWN => (MouseButton::Left, true),
            WM_LBUTTONUP => (MouseButton::Left, false),
            WM_RBUTTONDOWN => (MouseButton::Right, true),
            WM_RBUTTONUP => (MouseButton::Right, false),
            WM_MBUTTONDOWN => (MouseButton::Middle, true),
            WM_MBUTTONUP => (MouseButton::Middle, false),
            WM_XBUTTONDOWN => (which, true),
            WM_XBUTTONUP => (which, false),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                return self.send(InputEvent::Wheel {
                    horizontal: message == WM_MOUSEHWHEEL,
                    delta: high(wparam.0 as isize) as i16,
                });
            }
            _ => return self.moved(lparam),
        };
        self.moved(lparam);
        self.send(InputEvent::Button { button, down });
        // While a button is held, movements outside the window count too.
        let before = self.buttons.get();
        let bit = 1 << button as u32;
        self.buttons
            .set(if down { before | bit } else { before & !bit });
        // SAFETY: plain calls for a window of this thread.
        unsafe {
            if before == 0 && down {
                SetCapture(self.window);
            } else if before != 0 && self.buttons.get() == 0 {
                let _ = ReleaseCapture();
            }
        }
    }

    fn moved(&self, lparam: LPARAM) {
        if self.relative.get() {
            return;
        }
        let (x, y) = (low(lparam.0) as i16, high(lparam.0) as i16);
        let position = self.position_in_window(x.into(), y.into());
        // Windows also reports a movement when only the window has changed.
        if self.last_position.replace(position) != position
            && let Some((x, y)) = position
        {
            self.send(InputEvent::MoveTo { x, y });
        }
    }

    fn raw(&self, handle: HRAWINPUT) {
        let mut input = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        // SAFETY: a handle from the current message, and a buffer of the stated size.
        let copied = unsafe {
            GetRawInputData(
                handle,
                RID_INPUT,
                Some((&raw mut input).cast()),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if copied == u32::MAX || input.header.dwType != RIM_TYPEMOUSE.0 || !self.relative.get() {
            return;
        }
        // SAFETY: the type above says which side of the union is set.
        let mouse = unsafe { input.data.mouse };
        // Pens and virtual machines report positions, which mean nothing here.
        if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0
            || mouse.ulExtraInformation as usize == TAG
            || (mouse.lLastX, mouse.lLastY) == (0, 0)
        {
            return;
        }
        let clamp = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        self.send(InputEvent::MoveBy {
            dx: clamp(mouse.lLastX),
            dy: clamp(mouse.lLastY),
        });
    }

    /// Returns whether to keep the key from this machine.
    fn key(&self, key: &KBDLLHOOKSTRUCT) -> bool {
        // SAFETY: a plain call.
        if key.dwExtraInfo == TAG || unsafe { GetForegroundWindow() } != self.window {
            return false;
        }
        let down = !key.flags.contains(LLKHF_UP);
        let virtual_key = VIRTUAL_KEY(key.vkCode as u16);
        let modifier = match virtual_key {
            VK_LCONTROL => 1,
            VK_RCONTROL => 2,
            VK_LMENU => 4,
            VK_RMENU => 8,
            VK_LSHIFT => 16,
            VK_RSHIFT => 32,
            _ => 0,
        };
        let held = self.modifiers.get();
        self.modifiers.set(if down {
            held | modifier
        } else {
            held & !modifier
        });
        if down && held & 3 != 0 && held & 12 != 0 && held & 48 != 0 {
            match virtual_key {
                VK_Z => self.toggle_taken(),
                VK_X => {
                    self.send(InputEvent::ReleaseAll);
                    window::toggle_fullscreen(self.window);
                }
                // Windows may keep Delete for itself. End is what Remote Desktop uses for this.
                VK_DELETE | VK_END => {
                    if self.taken.get() {
                        self.send(InputEvent::ReleaseAll);
                        self.viewer.attention.notify_one();
                    }
                }
                VK_Q => window::finish(self.window.0 as isize),
                _ => return self.forward(key),
            }
            return true;
        }
        self.forward(key)
    }

    fn forward(&self, key: &KBDLLHOOKSTRUCT) -> bool {
        if let Some(event) = keys::from_hook(key) {
            self.send(event);
        }
        self.taken.get()
    }
}

extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(controls) = controls()
    {
        // SAFETY: with this code, Windows passes a valid structure.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if controls.key(key) {
            return LRESULT(1);
        }
    }
    // SAFETY: passes on what Windows gave us.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
