//! What the window asks Windows.

use eframe::egui::Color32;
use net::discovery::Kind;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_CLOAK, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumThreadWindows, EnumWindows, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, MB_ICONERROR, MessageBoxW,
    SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetWindowDisplayAffinity, SystemParametersInfoW, WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR,
};
use windows::core::{BOOL, HSTRING, w};

/// For what goes wrong before there is a window.
pub fn alarm(text: &str) {
    // SAFETY: strings that outlive the call.
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Tether"), MB_ICONERROR);
    }
}

/// Whether this machine has a battery.
pub fn is_laptop() -> bool {
    const NO_BATTERY: u8 = 128;
    const UNKNOWN: u8 = 255;
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: a valid local.
    let known = unsafe { GetSystemPowerStatus(&mut status) }.is_ok();
    known && status.BatteryFlag != UNKNOWN && status.BatteryFlag & NO_BATTERY == 0
}

/// What this device tells others that it is.
pub fn kind() -> Option<Kind> {
    Some(if is_laptop() {
        Kind::Laptop
    } else {
        Kind::Desktop
    })
}

/// Whether the user wants to see things move.
pub fn wants_animations() -> bool {
    let mut wanted = BOOL(1);
    // SAFETY: this query writes one BOOL.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut wanted).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    wanted.as_bool()
}

/// Colors the title bars of this thread's windows. Before Windows 11 they stay as they are.
pub fn color_title_bar(ground: Color32, text: Color32) {
    let native = |c: Color32| COLORREF(u32::from_le_bytes([c.r(), c.g(), c.b(), 0]));
    let colors = [native(ground), native(text)];
    // SAFETY: the callback gets the address of the colors, which outlive the call.
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(color_one),
            LPARAM(colors.as_ptr() as isize),
        );
    }
}

/// Lets another process bring its window to the front. Only the one in front may allow that.
pub fn let_come_to_front(process: u32) {
    // SAFETY: a plain call.
    let _ = unsafe { AllowSetForegroundWindow(process) };
}

/// The thread that owns the windows.
#[derive(Clone, Copy)]
pub struct WindowThread(u32);

impl WindowThread {
    pub fn current() -> Self {
        // SAFETY: no conditions.
        Self(unsafe { GetCurrentThreadId() })
    }

    /// Keeps the windows of the thread off the screen, whatever else shows them.
    pub fn cloak(self, on: bool) {
        let on = BOOL::from(on);
        // SAFETY: the callback gets the address of a local that outlives the call.
        let _ =
            unsafe { EnumThreadWindows(self.0, Some(cloak_one), LPARAM(&raw const on as isize)) };
    }
}

impl WindowThread {
    /// Keeps the thread's windows out of screenshots, and so from someone who views this screen from
    /// afar. Returns whether that worked.
    pub fn hide_from_capture(self) -> bool {
        let mut hidden = None;
        // SAFETY: the callback gets the address of a local that outlives the call.
        let _ =
            unsafe { EnumThreadWindows(self.0, Some(hide_one), LPARAM(&raw mut hidden as isize)) };
        hidden == Some(true)
    }
}

unsafe extern "system" fn hide_one(window: HWND, hidden: LPARAM) -> BOOL {
    // SAFETY: plain calls for a window of this thread, and the address that `hide_from_capture`
    // passes.
    unsafe {
        // Others are only there to receive messages.
        if GetWindowTextLengthW(window) > 0 {
            let done = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE)
                .or_else(|_| SetWindowDisplayAffinity(window, WDA_MONITOR))
                .is_ok();
            let hidden = hidden.0 as *mut Option<bool>;
            *hidden = Some(done && *hidden != Some(false));
        }
    }
    BOOL(1)
}

unsafe extern "system" fn cloak_one(window: HWND, on: LPARAM) -> BOOL {
    // SAFETY: `cloak` passes the address of a BOOL, which has the stated size.
    unsafe {
        let on = on.0 as *const BOOL;
        let _ = DwmSetWindowAttribute(window, DWMWA_CLOAK, on.cast(), size_of::<BOOL>() as u32);
    }
    BOOL(1)
}

/// Whether this program has a window that is neither hidden nor minimized.
pub fn window_is_visible() -> bool {
    let mut found = false;
    // SAFETY: the callback gets the address of a local that outlives the call.
    let _ = unsafe { EnumWindows(Some(is_shown), LPARAM(&raw mut found as isize)) };
    found
}

unsafe extern "system" fn is_shown(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: plain questions about a window, and the address that `window_is_visible` passes.
    unsafe {
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        let shown = process == GetCurrentProcessId()
            && IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool();
        if shown {
            *(found.0 as *mut bool) = true;
        }
        BOOL::from(!shown)
    }
}

unsafe extern "system" fn color_one(window: HWND, colors: LPARAM) -> BOOL {
    // SAFETY: `color_title_bar` passes the address of two colors. Each has the stated size.
    unsafe {
        let colors = &*(colors.0 as *const [COLORREF; 2]);
        for (what, color) in [DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR].iter().zip(colors) {
            let size = size_of::<COLORREF>() as u32;
            let _ = DwmSetWindowAttribute(window, *what, std::ptr::from_ref(color).cast(), size);
        }
    }
    BOOL(1)
}

/// Opens a web page in the browser. Only for addresses that are part of Tether.
pub fn open_page(address: &'static str) -> bool {
    let address = HSTRING::from(address);
    // SAFETY: strings that outlive the call.
    let result = unsafe { ShellExecuteW(None, w!("open"), &address, None, None, SW_SHOWNORMAL) };
    // Windows defines everything above 32 as success.
    result.0 as usize > 32
}
