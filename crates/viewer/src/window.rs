//! The stream window. Its thread does nothing but handle messages, so moving the window or a
//! slow frame never delays input.

use crate::Result;
use media::Gpu;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("TetherStream");

/// Closes the window from another thread. The numbers below `WM_APP` belong to Windows.
pub const WM_FINISH: u32 = WM_APP + 1;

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
    // SAFETY: plain values; a stale handle is reported as an error.
    let _ = unsafe {
        PostMessageW(
            Some(HWND(window as *mut _)),
            WM_FINISH,
            WPARAM(0),
            LPARAM(0),
        )
    };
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
