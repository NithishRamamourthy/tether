//! Checks the way of input through a stream whose two ends are both on this machine.
//!
//! Start `tether host` and `tether view --windowed` first. This presses keys and moves the mouse as a user
//! would. The viewer must take them and send them to the host, which injects them again with our
//! mark. A hook here measures how long that took, and keeps the marked input from any program.

use input::TAG;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Echo {
    Key(u32, bool),
    Mouse(u32, i32, i32),
}

static ECHOES: Mutex<Vec<(Instant, Echo)>> = Mutex::new(Vec::new());
/// Input of ours that the viewer failed to keep from this machine.
static LEAKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn record(echo: Echo) {
    if let Ok(mut echoes) = ECHOES.lock() {
        echoes.push((Instant::now(), echo));
    }
}

extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: Windows passes a valid structure whenever the code is not negative.
    unsafe {
        let key = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if code >= 0 && key.dwExtraInfo == TAG {
            record(Echo::Key(key.vkCode, !key.flags.contains(LLKHF_UP)));
            return LRESULT(1);
        }
        let result = CallNextHookEx(None, code, wparam, lparam);
        if code >= 0
            && result.0 == 0
            && let Ok(mut leaks) = LEAKS.lock()
        {
            leaks.push(key.vkCode);
        }
        result
    }
}

extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: as above.
    unsafe {
        let event = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if code >= 0 && event.dwExtraInfo == TAG {
            record(Echo::Mouse(wparam.0 as u32, event.pt.x, event.pt.y));
            return LRESULT(1);
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

fn pump(time: Duration, enough: impl Fn() -> bool) {
    let end = Instant::now() + time;
    let mut message = MSG::default();
    while Instant::now() < end && !enough() {
        // SAFETY: a valid local.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            MsgWaitForMultipleObjects(None, false, 1, QS_ALLINPUT);
        }
    }
}

fn echoes() -> Vec<(Instant, Echo)> {
    ECHOES.lock().map(|e| e.clone()).unwrap_or_default()
}

/// Sends input and waits for an echo that is `right`. Others can come from the person at the
/// machine. Returns the time it took, or all echoes.
fn send(input: INPUT, right: impl Fn(Echo) -> bool) -> Result<Duration, Vec<Echo>> {
    if let Ok(mut echoes) = ECHOES.lock() {
        echoes.clear();
    }
    let start = Instant::now();
    // From another thread, because this one must answer the hooks meanwhile.
    std::thread::spawn(move || {
        // SAFETY: one initialised structure of the stated size.
        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }
    });
    let find = || echoes().into_iter().find(|(_, e)| right(*e));
    pump(Duration::from_millis(100), || find().is_some());
    let found = find().map(|(at, _)| at - start);
    pump(Duration::from_millis(8), || false);
    found.ok_or_else(|| echoes().into_iter().map(|(_, e)| e).collect())
}

fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn movement(dx: i32, dy: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: MOUSEEVENTF_MOVE | flags,
                ..Default::default()
            },
        },
    }
}

/// Where the host should put its pointer. The picture keeps its shape, centred in the window.
fn on_host(viewer: HWND, at: POINT) -> POINT {
    let (mut client, mut origin) = (RECT::default(), POINT::default());
    // SAFETY: a live window and valid locals.
    let (width, height) = unsafe {
        let _ = GetClientRect(viewer, &mut client);
        let _ = ClientToScreen(viewer, &mut origin);
        (
            GetSystemMetrics(SM_CXSCREEN) as f64,
            GetSystemMetrics(SM_CYSCREEN) as f64,
        )
    };
    let (w, h) = (client.right as f64, client.bottom as f64);
    let scale = (w / width).min(h / height);
    let place = |at: i32, origin: i32, window: f64, screen: f64| {
        ((f64::from(at - origin) - (window - screen * scale) / 2.0) / scale).round() as i32
    };
    POINT {
        x: place(at.x, origin.x, w, width),
        y: place(at.y, origin.y, h, height),
    }
}

fn describe_foreground(viewer: HWND) {
    let mut class = [0u16; 100];
    // SAFETY: plain calls and a valid buffer.
    let (front, len) = unsafe {
        let front = GetForegroundWindow();
        (front, GetClassNameW(front, &mut class))
    };
    println!(
        "In front: {front:?}, class {}. The viewer is {viewer:?}.",
        String::from_utf16_lossy(&class[..len as usize])
    );
}

fn summary(what: &str, mut times: Vec<Duration>) {
    times.sort();
    println!(
        "{} of {what} arrived; median {:?}, 95% {:?}",
        times.len(),
        times.get(times.len() / 2),
        times.get(times.len() * 95 / 100)
    );
}

fn main() -> windows::core::Result<()> {
    // SAFETY: plain calls, and hook procedures that live as long as the program.
    let viewer = unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), None, 0)?;
        SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), None, 0)?;
        FindWindowW(w!("TetherStream"), None)?
    };
    // Windows lets a program choose the window in front only if it made the latest input.
    let _ = send(key(VK_F13, 0x64, KEYEVENTF_KEYUP), |_| true);
    // SAFETY: plain calls.
    let in_front = unsafe {
        let _ = SetForegroundWindow(viewer);
        pump(Duration::from_millis(200), || false);
        GetForegroundWindow() == viewer
    };
    if !in_front {
        println!("The viewer is not in front, so nothing was sent.");
        return Ok(());
    }

    // The mouse comes first: Windows would give its movements the mark of the last injected key.
    let mut times = Vec::new();
    for n in 0..100 {
        let at = 20000 + n * 200;
        let right = |echo| {
            let mut pointer = POINT::default();
            // SAFETY: a valid local.
            let _ = unsafe { GetCursorPos(&mut pointer) };
            let there = on_host(viewer, pointer);
            matches!(echo, Echo::Mouse(WM_MOUSEMOVE, x, y)
                if (x - there.x).abs() <= 2 && (y - there.y).abs() <= 2)
        };
        times.extend(send(movement(at, at, MOUSEEVENTF_ABSOLUTE), right));
    }
    summary("100 movements", times);

    // A window without a pointer image stands in for a game.
    // SAFETY: a system window class, and valid arguments. It goes away with the process.
    let cover = unsafe {
        let mut pointer = POINT::default();
        GetCursorPos(&mut pointer)?;
        let cover = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            None,
            WS_POPUP | WS_VISIBLE | WINDOW_STYLE(0x100), // SS_NOTIFY: take the mouse
            pointer.x - 100,
            pointer.y - 100,
            200,
            200,
            None,
            None,
            None,
            None,
        )?;
        SetClassLongPtrW(cover, GCLP_HCURSOR, 0);
        cover
    };
    let _ = send(movement(3, 0, MOUSE_EVENT_FLAGS(0)), |_| true);
    // SAFETY: plain calls on this thread's window.
    unsafe { SetCursor(None) };
    pump(Duration::from_millis(100), || false);
    // SAFETY: as above.
    unsafe { DestroyWindow(cover)? };
    pump(Duration::from_millis(100), || false);
    let mut pointer = POINT::default();
    // SAFETY: valid locals.
    unsafe { GetCursorPos(&mut pointer)? };
    let there = Echo::Mouse(WM_MOUSEMOVE, pointer.x + 40, pointer.y + 25);
    let moved = send(movement(40, 25, MOUSE_EVENT_FLAGS(0)), |e| e == there);
    println!("Hidden pointer: held at {pointer:?}; moved by (40, 25): {moved:?}");

    let is_key = |vk: VIRTUAL_KEY, down| move |e| e == Echo::Key(vk.0.into(), down);
    let mut failures = 0;
    let mut times = Vec::new();
    for _ in 0..100 {
        for (flags, down) in [(KEYBD_EVENT_FLAGS(0), true), (KEYEVENTF_KEYUP, false)] {
            match send(key(VK_F13, 0x64, flags), is_key(VK_F13, down)) {
                Ok(time) => times.push(time),
                Err(seen) => {
                    println!("After {} keys, one gave {seen:?}.", times.len());
                    describe_foreground(viewer);
                    failures += 1;
                    if failures > 5 {
                        println!("Leaked: {:x?}", LEAKS.lock());
                        return Ok(());
                    }
                }
            }
        }
    }
    summary("200 keys", times);
    for (name, vk) in [("Windows key", VK_LWIN), ("Alt", VK_LMENU), ("Tab", VK_TAB)] {
        let down = send(key(vk, 0, KEYBD_EVENT_FLAGS(0)), is_key(vk, true));
        let up = send(key(vk, 0, KEYEVENTF_KEYUP), is_key(vk, false));
        println!("{name}: {down:?} {up:?}");
    }

    println!("Keys that reached this machine: {:x?}", LEAKS.lock());
    Ok(())
}
