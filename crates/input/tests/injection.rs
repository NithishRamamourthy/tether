//! Injects real input, and checks it with hooks that keep it from reaching any program.
#![allow(clippy::unwrap_used)]

use input::{Injector, TAG, keys};
use proto::wire::{InputEvent, MouseButton};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seen {
    Key(u32, Option<InputEvent>),
    Mouse(u32, POINT, i32),
}

static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: Windows passes a valid structure whenever the code is not negative.
    unsafe {
        let key = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if code >= 0 && key.dwExtraInfo == TAG {
            SEEN.lock()
                .unwrap()
                .push(Seen::Key(key.vkCode, keys::from_hook(key)));
            return LRESULT(1);
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: as above.
    unsafe {
        let event = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if code >= 0 && event.dwExtraInfo == TAG {
            let data = i32::from((event.mouseData >> 16) as i16);
            SEEN.lock()
                .unwrap()
                .push(Seen::Mouse(wparam.0 as u32, event.pt, data));
            return LRESULT(1);
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// Runs `inject`, then handles messages until `count` events were seen.
fn observe(count: usize, inject: impl FnOnce() + Send + 'static) -> Vec<Seen> {
    SEEN.lock().unwrap().clear();
    let injecting = std::thread::spawn(inject);
    let end = Instant::now() + Duration::from_secs(3);
    let mut message = MSG::default();
    while Instant::now() < end && SEEN.lock().unwrap().len() < count {
        // SAFETY: a valid local.
        unsafe {
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_REMOVE);
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    // Input is handed to this thread's hooks, so it cannot wait before the loop ends.
    injecting.join().unwrap();
    SEEN.lock().unwrap().clone()
}

/// One test, because hooks see the input of all threads.
#[test]
fn input_arrives_as_sent() {
    // SAFETY: plain calls, and hook procedures that live as long as the program.
    let hooks = unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        [
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), None, 0).unwrap(),
            SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), None, 0).unwrap(),
        ]
    };
    let display = RECT {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 500,
    };

    // The scan code, whether it is extended, and the key that Windows must make of it.
    let table: [(u8, bool, u32); 18] = [
        (0x1D, false, 0xA2), // Left Ctrl
        (0x1D, true, 0xA3),  // Right Ctrl
        (0x2A, false, 0xA0), // Left Shift
        (0x36, false, 0xA1), // Right Shift
        (0x38, false, 0xA4), // Left Alt
        (0x38, true, 0xA5),  // Right Alt
        (0x5B, true, 0x5B),  // Left Windows
        (0x0F, false, 0x09), // Tab
        (0x01, false, 0x1B), // Escape
        (0x1C, true, 0x0D),  // Enter on the number pad
        (0x4B, true, 0x25),  // Left arrow
        (0x53, true, 0x2E),  // Delete
        (0x37, true, 0x2C),  // Print Screen
        (0x45, false, 0x90), // Num Lock
        (0x45, true, 0x13),  // Pause
        (0x3A, false, 0x14), // Caps Lock
        (0x58, false, 0x7B), // F12
        (0x64, false, 0x7C), // F13
    ];
    let mut wrong = Vec::new();
    for (scan, extended, vk) in table {
        let event = move |down| InputEvent::Key {
            scan,
            extended,
            down,
        };
        let seen = observe(2, move || {
            let mut injector = Injector::default();
            injector.apply(event(true), display);
            injector.apply(event(false), display);
            // Releasing twice must do nothing.
            injector.apply(event(false), display);
        });
        let expected = [
            Seen::Key(vk, Some(event(true))),
            Seen::Key(vk, Some(event(false))),
        ];
        if seen != expected {
            wrong.push((scan, extended, vk, seen));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#x?}");

    // Everything held is released when the session ends.
    let seen = observe(6, move || {
        let mut injector = Injector::default();
        for event in [
            InputEvent::Key {
                scan: 0x2A,
                extended: false,
                down: true,
            },
            InputEvent::Key {
                scan: 0x5B,
                extended: true,
                down: true,
            },
            InputEvent::Button {
                button: MouseButton::Forward,
                down: true,
            },
        ] {
            injector.apply(event, display);
        }
    });
    let released = seen[3..].iter().filter(|s| {
        matches!(
            s,
            Seen::Key(_, Some(InputEvent::Key { down: false, .. })) | Seen::Mouse(WM_XBUTTONUP, ..)
        )
    });
    assert_eq!((seen.len(), released.count()), (6, 3), "{seen:?}");

    // Positions are exact to the pixel.
    for (x, y, at) in [
        (0, 0, (0, 0)),
        (65535, 65535, (999, 499)),
        (32800, 32800, (500, 250)),
        (6560, 13132, (100, 100)),
    ] {
        let seen = observe(1, move || {
            Injector::default().apply(InputEvent::MoveTo { x, y }, display);
        });
        let point = POINT { x: at.0, y: at.1 };
        assert_eq!(seen, [Seen::Mouse(WM_MOUSEMOVE, point, 0)]);
    }
    let wheel = |horizontal, delta| InputEvent::Wheel { horizontal, delta };
    let seen = observe(3, move || {
        let mut injector = Injector::default();
        injector.apply(wheel(false, -120), display);
        injector.apply(wheel(true, 30), display);
        injector.apply(InputEvent::MoveBy { dx: 5, dy: -3 }, display);
    });
    assert!(
        matches!(
            seen[..],
            [
                Seen::Mouse(WM_MOUSEWHEEL, _, -120),
                Seen::Mouse(WM_MOUSEHWHEEL, _, 30),
                Seen::Mouse(WM_MOUSEMOVE, ..)
            ]
        ),
        "{seen:?}"
    );
    for hook in hooks {
        // SAFETY: our own hook, removed once.
        unsafe { UnhookWindowsHookEx(hook) }.unwrap();
    }
}
