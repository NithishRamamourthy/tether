//! The icon beside the clock. It also lets a second start of Tether find the first one.

use crate::icon;
use std::cell::RefCell;
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("TetherTray");
const ICON_EVENT: u32 = WM_APP + 1;
const SHOW: u32 = WM_APP + 2;
const QUIT: u32 = WM_APP + 3;
const COMMAND_OPEN: usize = 1;
const COMMAND_QUIT: usize = 2;

#[derive(Clone, Copy)]
pub enum Action {
    Open,
    Quit,
}

struct Tray {
    act: Box<dyn Fn(Action)>,
    icon: HICON,
    /// The message that Explorer sends when it has restarted and lost all icons.
    restarted: u32,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// Shows the window of a Tether that runs already with the same folder. Returns whether there
/// is one.
pub fn show_running(folder: &Path) -> bool {
    // SAFETY: plain calls with strings that outlive them.
    unsafe {
        let Ok(window) = FindWindowW(CLASS, &HSTRING::from(folder)) else {
            return false;
        };
        // Only the program that was just started may bring a window to the front, or pass that on.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        PostMessageW(Some(window), SHOW, WPARAM(0), LPARAM(0)).is_ok()
    }
}

/// Whether Tether already runs with this folder.
pub fn is_running(folder: &Path) -> bool {
    // SAFETY: strings that outlive the call.
    unsafe { FindWindowW(CLASS, &HSTRING::from(folder)) }.is_ok()
}

/// Asks every running window of this user to quit, whatever its folder. Returns whether there was
/// one.
pub fn quit_running() -> bool {
    // SAFETY: plain calls with a static string.
    unsafe {
        FindWindowW(CLASS, None)
            .and_then(|window| PostMessageW(Some(window), QUIT, WPARAM(0), LPARAM(0)))
            .is_ok()
    }
}

/// Shows the icon until the process ends.
pub fn start(folder: &Path, act: impl Fn(Action) + Send + 'static) {
    let title = HSTRING::from(folder);
    std::thread::spawn(move || {
        if let Err(error) = run(&title, Box::new(act)) {
            eprintln!("no tray icon: {error}");
        }
    });
}

fn run(title: &HSTRING, act: Box<dyn Fn(Action)>) -> windows::core::Result<()> {
    // SAFETY: the class and window belong to this thread, and the callback matches the type.
    // The icon's pixels are 32 by 32 with four bytes each, as stated.
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let mut pixels = icon::rgba(32);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let mask = [0u8; 32 * 32 / 8];
        let icon = CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), pixels.as_ptr())?;
        let restarted = RegisterWindowMessageW(w!("TaskbarCreated"));
        TRAY.set(Some(Tray {
            act,
            icon,
            restarted,
        }));
        // Not a message-only window, because those miss broadcasts.
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            title,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        add(window, icon);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

fn add(window: HWND, icon: HICON) {
    let mut data = data(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = ICON_EVENT;
    data.hIcon = icon;
    for (to, from) in data.szTip.iter_mut().zip("Tether".encode_utf16()) {
        *to = from;
    }
    // SAFETY: a valid structure that states its size.
    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
}

/// Takes the icon away. Otherwise it stays until the mouse passes over it.
pub fn remove(folder: &Path) {
    // SAFETY: plain calls, with a string and a structure that outlive them.
    unsafe {
        if let Ok(window) = FindWindowW(CLASS, &HSTRING::from(folder)) {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data(window));
        }
    }
}

fn act(action: Action) {
    TRAY.with_borrow(|tray| {
        if let Some(tray) = tray {
            (tray.act)(action);
        }
    });
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        SHOW => act(Action::Open),
        QUIT => act(Action::Quit),
        ICON_EVENT => match lparam.0 as u32 {
            WM_LBUTTONUP => act(Action::Open),
            WM_RBUTTONUP => {
                if let Some(action) = ask(window) {
                    act(action);
                }
            }
            _ => {}
        },
        _ => {
            let icon = TRAY.with_borrow(|tray| {
                let tray = tray.as_ref()?;
                (message == tray.restarted).then_some(tray.icon)
            });
            if let Some(icon) = icon {
                add(window, icon);
            }
            // SAFETY: passes on what Windows gave us.
            return unsafe { DefWindowProcW(window, message, wparam, lparam) };
        }
    }
    LRESULT(0)
}

fn ask(window: HWND) -> Option<Action> {
    // SAFETY: the menu is ours, and destroyed once. The window belongs to this thread.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let _ = AppendMenuW(menu, MF_STRING, COMMAND_OPEN, w!("Open Tether"));
        let _ = AppendMenuW(menu, MF_STRING, COMMAND_QUIT, w!("Quit"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None);
        let _ = DestroyMenu(menu);
        match chosen.0 as usize {
            COMMAND_OPEN => Some(Action::Open),
            COMMAND_QUIT => Some(Action::Quit),
            _ => None,
        }
    }
}
