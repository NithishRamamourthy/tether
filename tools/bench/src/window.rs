//! The two windows of a run and their message handling.

use media::Gpu;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

const ESCAPE_KEY: usize = 0x1B;
const CLASS: PCWSTR = w!("TetherBench");

/// Where each window goes, in desktop pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub motion: RECT,
    pub stream: RECT,
}

impl Layout {
    pub fn for_display(gpu: &Gpu, fullscreen: bool) -> Result<Self> {
        // SAFETY: plain COM call on a live output.
        let desc = unsafe { gpu.output.GetDesc()? };
        Ok(Self::within(desc.DesktopCoordinates, fullscreen))
    }

    /// Motion on the left half and the stream on the right, so neither hides the other.
    /// A fullscreen stream covers the motion window, which capture still sees.
    fn within(display: RECT, fullscreen: bool) -> Self {
        let width = display.right - display.left;
        let height = display.bottom - display.top;
        let middle = display.left + width / 2;
        let margin = width / 64;
        let motion = RECT {
            left: display.left + margin,
            top: display.top + margin,
            right: middle - margin,
            bottom: display.bottom - margin,
        };
        let stream_width = width / 2 - 2 * margin;
        let stream = RECT {
            left: middle + margin,
            top: display.top + margin,
            right: middle + margin + stream_width,
            bottom: display.top + margin + stream_width * height / width.max(1),
        };
        Self {
            motion,
            stream: if fullscreen { display } else { stream },
        }
    }
}

/// A window owned by the thread that created it.
pub struct Window(HWND);

impl Window {
    /// Shows the decoded stream. It is hidden from capture so that it does not mirror itself.
    pub fn stream(rect: RECT, fullscreen: bool) -> Result<Self> {
        let style = if fullscreen {
            WS_POPUP
        } else {
            WS_CAPTION | WS_SYSMENU
        };
        let title = w!("Tether loopback benchmark (Esc to stop)");
        let window = Self::create(title, rect, style, WS_EX_TOPMOST)?;
        // SAFETY: the window was just created by this thread.
        unsafe {
            SetWindowDisplayAffinity(window.0, WDA_EXCLUDEFROMCAPTURE)?;
            let _ = ShowWindow(window.0, SW_SHOW);
            // Gives Esc somewhere to go. Windows may refuse; a click on the window also works.
            let _ = SetForegroundWindow(window.0);
        }
        Ok(window)
    }

    /// Holds the animation. It never takes the focus.
    pub fn motion(rect: RECT) -> Result<Self> {
        let ex_style = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let window = Self::create(w!("Tether motion"), rect, WS_POPUP, ex_style)?;
        // SAFETY: the window was just created by this thread.
        let _ = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
        Ok(window)
    }

    fn create(
        title: PCWSTR,
        rect: RECT,
        style: WINDOW_STYLE,
        ex_style: WINDOW_EX_STYLE,
    ) -> Result<Self> {
        // SAFETY: the class name and procedure are static, and all pointers are valid locals.
        // Registering the class a second time fails harmlessly.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_procedure),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS,
                ..Default::default()
            });
            CreateWindowExW(
                ex_style,
                CLASS,
                title,
                style,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                Some(instance),
                None,
            )
            .map(Self)
        }
    }

    pub fn handle(&self) -> HWND {
        self.0
    }

    /// Handles waiting messages. Returns true if the user asked to stop.
    pub fn pump(&self) -> bool {
        let mut stop = false;
        let mut message = MSG::default();
        // SAFETY: the message is a valid local, filled before it is used.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                stop |= message.message == WM_QUIT
                    || (message.message == WM_KEYDOWN && message.wParam.0 == ESCAPE_KEY);
                DispatchMessageW(&message);
            }
        }
        stop
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: `Window` holds an HWND, so it is not Send: this is the creating thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CLOSE => {
            // The window must outlive its swapchain, so only report the request.
            // SAFETY: posts to this thread's own queue.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // Moving the window or opening its menu runs a message loop inside Windows, which
        // would stop the viewer thread and spoil the measurement.
        WM_SYSCOMMAND
            if [SC_MOVE, SC_SIZE, SC_MOUSEMENU, SC_KEYMENU]
                .contains(&(wparam.0 as u32 & 0xFFF0)) =>
        {
            LRESULT(0)
        }
        WM_NCRBUTTONUP => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: forwards the arguments Windows passed in.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_do_not_overlap_and_stay_on_the_display() {
        let display = RECT {
            left: -2560,
            top: 100,
            right: 0,
            bottom: 1540,
        };
        let layout = Layout::within(display, false);
        assert!(layout.motion.right <= layout.stream.left);
        for rect in [layout.motion, layout.stream] {
            assert!(rect.left >= display.left && rect.right <= display.right);
            assert!(rect.top >= display.top && rect.bottom <= display.bottom);
        }
        assert_eq!(Layout::within(display, true).stream, display);
    }
}
