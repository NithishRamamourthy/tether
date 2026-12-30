//! What the hands at this computer do: Windows asks here first, before any program hears of it.

use crate::desk::{Desk, dpi, pointer};
use crate::field::Field;
use crate::layout::Monitors;
use input::TAG;
use input::inject::release_held_keys;
use input::keys::{self, modifier};
use proto::mouse::STEPS;
use proto::wire::{InputEvent, MouseButton};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("TetherPointer");
const FIELD_CLASS: PCWSTR = w!("TetherField");
/// Of the edge, for a shortcut.
const MIDDLE: u16 = 32768;
/// The numbers below `WM_APP` belong to Windows.
const WM_AWAY: u32 = WM_APP + 1;
/// Touches and pens also move the mouse, and mark it with this.
const TOUCH: usize = 0xFF51_5700;
/// For so long, Windows may still count from where the pointer was before.
const SETTLE: Duration = Duration::from_millis(60);

thread_local! {
    /// The hooks and the window get no pointer of ours, but all run on this thread.
    static HANDS: RefCell<Option<Rc<Hands>>> = const { RefCell::new(None) };
}

struct Hands {
    desk: Arc<Desk>,
    cover: HWND,
    field: Option<Field>,
    /// Which of Ctrl, Alt, Shift and Windows are held.
    held: Cell<u8>,
    /// Where the pointer was before we parked it, and when that was.
    parked: Cell<Option<(POINT, Instant)>>,
}

/// Hides the pointer, from any thread, once the mouse is away.
pub fn hide_pointer(cover: isize) {
    // SAFETY: plain values. A window that is gone makes it fail.
    let _ = unsafe { PostMessageW(Some(HWND(cover as *mut _)), WM_AWAY, WPARAM(0), LPARAM(0)) };
}

pub fn show_pointer(cover: isize) {
    // SAFETY: a plain call. A window that is gone makes it fail.
    let _ = unsafe { ShowWindowAsync(HWND(cover as *mut _), SW_HIDE) };
}

/// Asks the thread of [`run`] to end.
pub fn end(thread: u32) {
    // SAFETY: plain values.
    let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
}

/// Without this, Windows scales positions on some displays.
pub fn count_real_pixels() {
    // SAFETY: a plain call for the current thread.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Windows does not call the keyboard hook of a program that is in front and has asked for raw
/// input. The library behind our window asks for it, although nothing here uses it.
fn drop_raw_input() {
    // The numbers of a mouse and a keyboard.
    for usage in [2, 6] {
        let device = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: usage,
            dwFlags: RIDEV_REMOVE,
            ..Default::default()
        };
        // SAFETY: a valid local, with its size. It fails if nobody has asked, which is fine.
        let _ = unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) };
    }
}

/// Watches the mouse and the keyboard until [`end`]. Tells `ready` its thread, or what went wrong.
pub fn run(desk: Arc<Desk>, ready: &Sender<windows::core::Result<u32>>) {
    // Each movement of the mouse waits for this thread. Without a raised priority it still works.
    let _ = media::process::raise_priority();
    count_real_pixels();
    drop_raw_input();
    let cover = match cover() {
        Ok(cover) => cover,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    desk.cover.store(cover.0 as isize, Relaxed);
    // Without it, everything else works.
    let field = window(FIELD_CLASS).ok();
    desk.field.store(field.map_or(0, |f| f.0 as isize), Relaxed);
    let hands = Rc::new(Hands {
        desk,
        cover,
        field: field.map(Field::new),
        held: Cell::new(0),
        parked: Cell::new(None),
    });
    HANDS.set(Some(hands));
    // SAFETY: the procedures are static and run on this thread, which handles messages below. Both
    // hooks and the window are ours, and removed once.
    unsafe {
        let hooks = [
            SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0),
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0),
        ];
        let problem = hooks.iter().find_map(|hook| hook.clone().err());
        let _ = ready.send(problem.clone().map_or(Ok(GetCurrentThreadId()), Err));
        if problem.is_none() {
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
        for hook in hooks.into_iter().flatten() {
            let _ = UnhookWindowsHookEx(hook);
        }
        HANDS.set(None);
        let _ = DestroyWindow(cover);
        if let Some(field) = field {
            let _ = DestroyWindow(field);
        }
    }
}

/// A window of a few pixels that cannot be seen. While the pointer is on it, neither can that.
fn cover() -> windows::core::Result<HWND> {
    let window = window(CLASS)?;
    // SAFETY: our own window.
    unsafe { SetLayeredWindowAttributes(window, Default::default(), 1, LWA_ALPHA)? };
    Ok(window)
}

/// Hidden, and never in front of what the user works with.
fn window(class: PCWSTR) -> windows::core::Result<HWND> {
    // SAFETY: static strings and a static procedure. Registering the class again fails harmlessly.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_procedure),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        let layered = if class == CLASS {
            WS_EX_LAYERED
        } else {
            Default::default()
        };
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | layered,
            class,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            5,
            5,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(hands) = hands()
        && let Some(field) = hands.field.as_ref().filter(|field| field.is(window))
    {
        if field.hears(message, wparam, lparam, &hands.desk) {
            return LRESULT(0);
        }
        // SAFETY: forwards the arguments Windows passed in.
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    }
    match message {
        WM_AWAY => {
            if let Some(hands) = hands() {
                hands.park();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            // SAFETY: a plain call.
            unsafe { SetCursor(None) };
            LRESULT(1)
        }
        // SAFETY: forwards the arguments Windows passed in.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn hands() -> Option<Rc<Hands>> {
    HANDS.with_borrow(Clone::clone)
}

impl Hands {
    /// Puts the pointer where it has room to every side, and out of sight.
    fn park(&self) {
        // It may be back already.
        if !self.desk.is_away() {
            return;
        }
        release_held_keys();
        let before = pointer();
        // SAFETY: plain calls with our own window.
        unsafe {
            let x = GetSystemMetrics(SM_CXSCREEN) / 2;
            let y = GetSystemMetrics(SM_CYSCREEN) / 2;
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSIZE;
            let _ = SetWindowPos(self.cover, Some(HWND_TOPMOST), x - 2, y - 2, 0, 0, flags);
            let _ = SetCursorPos(x, y);
        }
        self.parked.set(before.map(|at| (at, Instant::now())));
        // The other thread may have shown it again meanwhile.
        if !self.desk.is_away() {
            show_pointer(self.cover.0 as isize);
        }
    }

    /// Returns whether to keep it from this computer.
    fn mouse(&self, message: u32, info: &MSLLHOOKSTRUCT) -> bool {
        if info.dwExtraInfo == TAG || info.dwExtraInfo & 0xFFFF_FF00 == TOUCH {
            return false;
        }
        if !self.desk.is_away() {
            return message == WM_MOUSEMOVE
                && pointer()
                    .is_some_and(|from| from != info.pt && self.runs_into_edge(from, info.pt));
        }
        let data = (info.mouseData >> 16) as i16;
        let which = if data as u16 == XBUTTON1 {
            MouseButton::Back
        } else {
            MouseButton::Forward
        };
        let (button, down) = match message {
            WM_MOUSEMOVE => {
                self.moved(info.pt);
                return true;
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                self.desk.send(InputEvent::Wheel {
                    horizontal: message == WM_MOUSEHWHEEL,
                    delta: data,
                });
                return true;
            }
            WM_LBUTTONDOWN => (MouseButton::Left, true),
            WM_LBUTTONUP => (MouseButton::Left, false),
            WM_RBUTTONDOWN => (MouseButton::Right, true),
            WM_RBUTTONUP => (MouseButton::Right, false),
            WM_MBUTTONDOWN => (MouseButton::Middle, true),
            WM_MBUTTONUP => (MouseButton::Middle, false),
            WM_XBUTTONDOWN => (which, true),
            WM_XBUTTONUP => (which, false),
            _ => return false,
        };
        self.desk.send(InputEvent::Button { button, down });
        true
    }

    fn runs_into_edge(&self, from: POINT, to: POINT) -> bool {
        // Windows gives the point that the hand wants, which may be outside of all displays.
        // SAFETY: plain calls.
        let whole = unsafe {
            [
                SM_XVIRTUALSCREEN,
                SM_YVIRTUALSCREEN,
                SM_CXVIRTUALSCREEN,
                SM_CYVIRTUALSCREEN,
            ]
            .map(|which| GetSystemMetrics(which))
        };
        let [left, top, width, height] = whole;
        let is_inside =
            to.x > left && to.y > top && to.x < left + width - 1 && to.y < top + height - 1;
        // Most movements end here. Displays of different sizes leave corners that need a look.
        let monitors = Monitors::now();
        if is_inside && monitors.nearest(to) == to {
            return false;
        }
        self.desk.crosses(&monitors, from, to)
    }

    /// The pointer stays where it is, so each movement is told as the way from there.
    fn moved(&self, to: POINT) {
        let Some(base) = pointer() else { return };
        let way = |from: POINT| (to.x - from.x, to.y - from.y);
        let length = |(x, y): (i32, i32)| x.abs().max(y.abs());
        let (dx, dy) = match self.parked.get() {
            // The hand may have moved just before the pointer was parked.
            Some((before, at)) if at.elapsed() < SETTLE => {
                std::cmp::min_by_key(way(base), way(before), |&way| length(way))
            }
            _ => way(base),
        };
        if (dx, dy) == (0, 0) {
            return;
        }
        let scale = 96.0 / dpi(base) * STEPS;
        let steps = |by: i32| (by as f32 * scale).clamp(-32768.0, 32767.0) as i16;
        self.desk.send(InputEvent::MoveBy {
            dx: steps(dx),
            dy: steps(dy),
        });
    }

    /// Returns whether to keep it from this computer.
    fn key(&self, key: &KBDLLHOOKSTRUCT) -> bool {
        if key.dwExtraInfo == TAG {
            return false;
        }
        let down = !key.flags.contains(LLKHF_UP);
        let virtual_key = VIRTUAL_KEY(key.vkCode as u16);
        let modifier = modifier(virtual_key);
        let held = self.held.get();
        self.held.set(if down {
            held | modifier
        } else {
            held & !modifier
        });
        if down && keys::is_shortcut(held) {
            match virtual_key {
                VK_Q => {
                    self.desk.pause(!self.desk.is_paused(), None);
                    return true;
                }
                VK_Z if self.desk.take() || self.desk.give(None, MIDDLE) => return true,
                _ => {}
            }
        }
        if !self.desk.is_away() {
            return false;
        }
        if let Some(event) = keys::from_hook(key) {
            self.desk.send(event);
        }
        true
    }
}

extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(hands) = hands()
    {
        // SAFETY: with this code, Windows passes a valid structure.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if hands.mouse(wparam.0 as u32, info) {
            return LRESULT(1);
        }
    }
    // SAFETY: passes on what Windows gave us.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(hands) = hands()
    {
        // SAFETY: with this code, Windows passes a valid structure.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if hands.key(key) {
            return LRESULT(1);
        }
    }
    // SAFETY: passes on what Windows gave us.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
