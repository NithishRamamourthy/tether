//! The stream window. Its thread does nothing but handle messages, so moving the window or a
//! slow frame never delays input.

use crate::{Result, controls};
use media::Gpu;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, GetMonitorInfoW, GetStockObject, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("TetherStream");

/// The number that `crates/app/build.rs` gives the icon. Other programs may have none.
const ICON: PCWSTR = PCWSTR(std::ptr::without_provenance(1));

/// Closes the window from another thread. The numbers below `WM_APP` belong to Windows.
const WM_FINISH: u32 = WM_APP + 1;

/// Pauses from another thread, or goes on.
const WM_PAUSE: u32 = WM_APP + 3;

/// The host's cursor changed.
const WM_CURSOR: u32 = WM_APP + 2;

/// Set when the window's size or visibility changed. There is one stream window per process.
static REDRAW: AtomicBool = AtomicBool::new(false);

pub fn take_redraw() -> bool {
    REDRAW.swap(false, Relaxed)
}

pub struct Window {
    handle: HWND,
}

impl Window {
    pub fn new(gpu: &Gpu, fullscreen: bool, hide_from_capture: bool) -> Result<Self> {
        // SAFETY: plain COM call on a live output.
        let display = unsafe { gpu.output.GetDesc() }?.DesktopCoordinates;
        let (style, rect) = if fullscreen {
            (WS_POPUP, display)
        } else {
            (WS_OVERLAPPEDWINDOW, centred(display))
        };
        // SAFETY: the class name and procedure are static, and all pointers are valid locals.
        // Registering the class a second time fails harmlessly.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_procedure),
                hInstance: instance,
                hIcon: LoadIconW(Some(instance), ICON).unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: CLASS,
                ..Default::default()
            });
            let handle = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("Tether"),
                style,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                Some(instance),
                None,
            )?;
            let window = Self { handle };
            if hide_from_capture {
                SetWindowDisplayAffinity(handle, WDA_EXCLUDEFROMCAPTURE)?;
            }
            let _ = ShowWindow(handle, SW_SHOW);
            let _ = SetForegroundWindow(handle);
            Ok(window)
        }
    }

    /// For other threads. It stays valid until `run` has returned and `self` is dropped.
    pub fn raw(&self) -> isize {
        self.handle.0 as isize
    }

    pub fn handle(&self) -> HWND {
        self.handle
    }

    /// Handles messages until the window is asked to close.
    pub fn run(&self) {
        let mut message = MSG::default();
        // SAFETY: the message is a valid local, filled before it is used.
        unsafe {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: `Window` holds an HWND, so it is not Send: this is the creating thread.
        let _ = unsafe { DestroyWindow(self.handle) };
    }
}

/// Usable from any thread. A window that is gone makes both do nothing.
pub fn set_title(window: isize, title: &str) {
    // SAFETY: the string outlives the call, and a stale handle is reported as an error.
    let _ = unsafe { SetWindowTextW(HWND(window as *mut _), &HSTRING::from(title)) };
}

pub fn finish(window: isize) {
    post(window, WM_FINISH, 0);
}

pub fn pause(window: isize, paused: bool) {
    post(window, WM_PAUSE, paused.into());
}

fn post(window: isize, message: u32, value: usize) {
    let window = HWND(window as *mut _);
    // SAFETY: plain values; a stale handle is reported as an error.
    let _ = unsafe { PostMessageW(Some(window), message, WPARAM(value), LPARAM(0)) };
}

pub fn cursor_changed(window: isize) {
    post(window, WM_CURSOR, 0);
}

pub fn is_fullscreen(window: HWND) -> bool {
    // SAFETY: a plain call. For a window that is gone it returns zero.
    unsafe { GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == 0 }
}

/// Gets out of the way, or comes back to the front.
pub fn minimise(window: HWND, away: bool) {
    // SAFETY: plain calls for a window of this thread.
    unsafe {
        if away {
            let _ = ShowWindow(window, SW_MINIMIZE);
        } else {
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
    }
}

/// Fills the display that the window is on, or goes back to a normal window.
pub fn toggle_fullscreen(window: HWND) {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a window of this thread, and a structure that states its size.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let (style, rect) = if is_fullscreen(window) {
            (WS_OVERLAPPEDWINDOW, centred(info.rcMonitor))
        } else {
            (WS_POPUP, info.rcMonitor)
        };
        SetWindowLongPtrW(window, GWL_STYLE, (style | WS_VISIBLE).0 as isize);
        let _ = SetWindowPos(
            window,
            None,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER | SWP_FRAMECHANGED,
        );
    }
}

/// Three quarters of the display.
fn centred(display: RECT) -> RECT {
    let (width, height) = (display.right - display.left, display.bottom - display.top);
    RECT {
        left: display.left + width / 8,
        top: display.top + height / 8,
        right: display.right - width / 8,
        bottom: display.bottom - height / 8,
    }
}

extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_CURSOR {
        controls::cursor_changed();
        return LRESULT(0);
    }
    if message == WM_PAUSE {
        controls::pause(wparam.0 != 0);
        return LRESULT(0);
    }
    if let Some(result) = controls::handle(message, wparam, lparam) {
        return result;
    }
    match message {
        // The window must outlive its swapchain, so only leave the message loop.
        WM_CLOSE | WM_FINISH => {
            // SAFETY: posts to this thread's own queue.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_SIZE | WM_SHOWWINDOW => {
            REDRAW.store(true, Relaxed);
            // SAFETY: forwards the arguments Windows passed in.
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: forwards the arguments Windows passed in.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}
