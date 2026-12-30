//! Presses keys and moves the mouse on the host.

use crate::TAG;
use crate::keys::PAUSE;
use crate::touch::Touch;
use proto::wire::{InputEvent, MouseButton};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Remembers what it holds down, and lets go of it when dropped.
///
/// Windows ignores this input while a program with administrator rights is in front, unless we
/// have them too.
#[derive(Default)]
pub struct Injector {
    keys: Vec<(u8, bool)>,
    buttons: Vec<MouseButton>,
    touch: Touch,
}

impl Injector {
    /// `display` is where the picture comes from, in desktop pixels.
    pub fn apply(&mut self, event: InputEvent, display: RECT) {
        match event {
            InputEvent::Key {
                scan,
                extended,
                down,
            } => {
                let key = (scan, extended);
                let held = self.keys.contains(&key);
                match (held, down) {
                    (false, true) => self.keys.push(key),
                    (true, false) => self.keys.retain(|k| *k != key),
                    // The key repeats.
                    (true, true) => {}
                    // It was released already, when the connection broke.
                    (false, false) => return,
                }
                send_key(scan, extended, down);
            }
            InputEvent::Button { button, down } => {
                match (self.buttons.contains(&button), down) {
                    (false, true) => self.buttons.push(button),
                    (true, false) => self.buttons.retain(|b| *b != button),
                    _ => return,
                }
                send_button(button, down);
            }
            InputEvent::MoveTo { x, y } => {
                let at = pixel(x, y, display);
                move_to(at.x, at.y);
            }
            InputEvent::Touch { x, y, .. } | InputEvent::PenAt { x, y } => {
                self.touch.apply(event, pixel(x, y, display));
            }
            InputEvent::Pen(_) => self.touch.apply(event, POINT::default()),
            InputEvent::MoveBy { dx, dy } => {
                send_mouse(MOUSEEVENTF_MOVE, dx.into(), dy.into(), 0);
            }
            InputEvent::Wheel { horizontal, delta } => {
                let flags = if horizontal {
                    MOUSEEVENTF_HWHEEL
                } else {
                    MOUSEEVENTF_WHEEL
                };
                send_mouse(flags, 0, 0, i32::from(delta) as u32);
            }
            InputEvent::ReleaseAll => self.release_all(),
            InputEvent::Text(c) => send_text(c),
            // See `gamepad`.
            InputEvent::Pad { .. } => {}
        }
    }

    /// Moves the pointer to a desktop pixel.
    pub fn move_to(&self, x: i32, y: i32) {
        move_to(x, y);
    }

    /// Call often: what rests on the screen has to be told to Windows again and again.
    pub fn go_on(&mut self) {
        self.touch.go_on();
    }

    pub fn release_all(&mut self) {
        self.touch.release_all();
        for (scan, extended) in self.keys.drain(..) {
            send_key(scan, extended, false);
        }
        for button in self.buttons.drain(..) {
            send_button(button, false);
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Lets go of every key that Windows believes to be held, for when the hands go on elsewhere.
pub fn release_held_keys() {
    /// Belongs to no key. Between Alt or Windows and its release, it keeps menus closed.
    const NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
    let key = |key: VIRTUAL_KEY, up: bool| {
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        send(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: flags,
                    dwExtraInfo: TAG,
                    ..Default::default()
                },
            },
        });
    };
    let mut first = true;
    // The first numbers are mouse buttons.
    for code in 8..=254u16 {
        let which = VIRTUAL_KEY(code);
        // These three stand for whichever side is held, which has a number of its own.
        let is_either = matches!(which, VK_SHIFT | VK_CONTROL | VK_MENU);
        // SAFETY: a plain call.
        if is_either || unsafe { GetAsyncKeyState(code.into()) } >= 0 {
            continue;
        }
        if std::mem::take(&mut first) {
            key(NOTHING, false);
            key(NOTHING, true);
        }
        key(which, true);
    }
}

fn send(input: INPUT) {
    // SAFETY: one initialised structure of the stated size. The only failure is that Windows
    // protects the program in front, and nothing can be done about that here.
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

fn send_key(scan: u8, extended: bool, down: bool) {
    let (key, mut flags) = match (scan, extended) {
        PAUSE => (VK_PAUSE, KEYBD_EVENT_FLAGS(0)),
        (_, true) => (VIRTUAL_KEY(0), KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY),
        (_, false) => (VIRTUAL_KEY(0), KEYEVENTF_SCANCODE),
    };
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    send(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan.into(),
                dwFlags: flags,
                dwExtraInfo: TAG,
                ..Default::default()
            },
        },
    });
}

/// Types a character that may not be on the host's keyboard. No key is held in between.
fn send_text(c: char) {
    let mut units = [0; 2];
    for &unit in c.encode_utf16(&mut units).iter() {
        for up in [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP] {
            send(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | up,
                        dwExtraInfo: TAG,
                        ..Default::default()
                    },
                },
            });
        }
    }
}

fn send_button(button: MouseButton, down: bool) {
    let (press, release, data) = match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        MouseButton::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
        MouseButton::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
    };
    send_mouse(if down { press } else { release }, 0, 0, data.into());
}

fn send_mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                dwExtraInfo: TAG,
                ..Default::default()
            },
        },
    });
}

/// The desktop pixel for a place in the picture of `display`.
fn pixel(x: u16, y: u16, display: RECT) -> POINT {
    let pixel = |at: u16, start: i32, end: i32| {
        let last = i64::from((end - start - 1).max(0));
        start + ((i64::from(at) * last + 32767) / 65535) as i32
    };
    POINT {
        x: pixel(x, display.left, display.right),
        y: pixel(y, display.top, display.bottom),
    }
}

/// Moves the pointer to a desktop pixel.
fn move_to(x: i32, y: i32) {
    // SAFETY: plain calls.
    let [left, top, width, height] = unsafe {
        [
            SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
            SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN,
        ]
        .map(|metric| GetSystemMetrics(metric))
    };
    // Windows wants 65536ths of the whole desktop. Aim for the middle of the pixel, because it
    // rounds down.
    let scaled = |at: i32, start: i32, size: i32| {
        ((i64::from(at - start) * 65536 + 32768) / i64::from(size.max(1))) as i32
    };
    send_mouse(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        scaled(x, left, width),
        scaled(y, top, height),
        0,
    );
}
