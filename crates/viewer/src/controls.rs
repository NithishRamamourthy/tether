//! Takes the keyboard and mouse while the stream window is in front, and sends them to the host.
//!
//! The pointer has two modes. Normally the local pointer moves freely and the host's follows it
//! to the same place. When a program on the host hides its pointer, as games do, only the raw
//! movements count, and the local pointer is hidden and held in place.
//!
//! As a second monitor, it starts the other way round: the host's own mouse is in use, and the
//! local pointer is moved to where the host's is. That is faster than drawing one.
//!
//! Opening the panel with its shortcut gives the pointer to this machine, so that the panel's
//! buttons can be clicked, and closing it gives the pointer back.

use crate::panel::{Button, Opened, Place};
use crate::window::{self, Window};
use crate::{Viewer, lock};
use clipboard::drops;
use input::TAG;
use input::keys::{self, modifier};
use media::Size;
use media::present::fit;
use proto::wire::{CursorState, InputEvent, MouseButton, Pen, Phase};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::Pointer::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The number of the shortcut that works anywhere while paused.
const RESUME_KEY: i32 = 1;
/// The keys of the shortcut may still be held when the window has gone.
const KEYS_HELD: Duration = Duration::from_millis(600);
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
    panel: Cell<Opened>,
    /// The panel's button under the pointer, and the one that the mouse button went down on.
    hovered: Cell<Option<Button>>,
    pressed: Cell<Option<Button>>,
    paused_at: Cell<Option<Instant>>,
    /// Windows' number for each finger that the host knows.
    fingers: Cell<[Option<u32>; InputEvent::FINGERS]>,
}

/// Its scan code.
const LEFT_CTRL: u8 = 0x1D;
const ALT: u8 = 4 | 8;
const WINDOWS: u8 = 64 | 128;

/// Whether Windows itself acts on this key, with those modifiers held.
fn is_for_windows(key: VIRTUAL_KEY, held: u8) -> bool {
    modifier(key) & WINDOWS != 0
        || held & WINDOWS != 0
        || key == VK_TAB && held & ALT != 0
        || key == VK_ESCAPE && held & (1 | 2 | ALT) != 0
}

/// Who gets a key while the user leaves the shortcuts of Windows with this machine: the host,
/// and this machine. Both must know which modifiers are held. Both also hear of each key that
/// goes up, since the modifiers may have changed since it went down; a key that was not down
/// does nothing then.
fn share_out(key: VIRTUAL_KEY, held: u8, down: bool) -> (bool, bool) {
    let here = is_for_windows(key, held);
    (!down || !here, !down || here || modifier(key) != 0)
}

fn swapped(button: MouseButton) -> MouseButton {
    match button {
        MouseButton::Left => MouseButton::Right,
        MouseButton::Right => MouseButton::Left,
        other => other,
    }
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
        panel: Cell::default(),
        hovered: Cell::default(),
        pressed: Cell::default(),
        paused_at: Cell::default(),
        fingers: Cell::default(),
    });
    if controls.viewer.options.measurements {
        controls.panel.set(Opened::Quietly);
        controls.show_panel();
    }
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
    // SAFETY: a plain call for a window of this thread.
    unsafe { DragAcceptFiles(controls.window, true) };
    controls.check_focus();
    Attached
}

/// Follows a change of [`Viewer::host_cursor`].
pub fn cursor_changed() {
    if let Some(controls) = controls() {
        controls.update_mode();
    }
}

/// Pauses, or goes on.
pub fn pause(paused: bool) {
    if let Some(controls) = controls() {
        controls.pause(paused);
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
        WM_TIMER if wparam.0 == FOCUS_TIMER => {
            controls.check_focus();
            controls.check_hovered();
        }
        WM_HOTKEY if wparam.0 == RESUME_KEY as usize => {
            if controls
                .paused_at
                .get()
                .is_some_and(|at| at.elapsed() > KEYS_HELD)
            {
                controls.pause(false);
            }
        }
        WM_SIZE | WM_MOVE | WM_DPICHANGED => {
            // The user has brought the window back.
            if message == WM_SIZE && wparam.0 as u32 != SIZE_MINIMIZED {
                controls.pause(false);
            }
            controls.hold_pointer();
            controls.viewer.panel.window_changed();
            return None;
        }
        // Alt reaches the window when the shortcuts of Windows stay here. It must not open the
        // window's menu.
        WM_SYSKEYDOWN | WM_SYSKEYUP
            if controls.taken.get() && !controls.viewer.options.windows_keys => {}
        WM_SETCURSOR
            if low(lparam.0) == HTCLIENT as u16 && (controls.taken.get() || controls.follows()) =>
        {
            if controls.under_pointer().0 {
                return None; // The usual arrow.
            }
            let shapes = lock(&controls.viewer.shapes);
            let cursor = *lock(&controls.viewer.host_cursor);
            let elsewhere = cursor.is_some_and(|c| !c.visible || !c.inside);
            if elsewhere && matches!(controls.panel.get(), Opened::WithMouse { .. }) {
                return None;
            }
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
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERLEAVE => {
            // Otherwise Windows makes a mouse of it.
            return controls.touch(message, wparam).then_some(LRESULT(0));
        }
        WM_DROPFILES => {
            controls.dropped(HDROP(wparam.0 as *mut _));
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

    /// While paused, the window is out of the way, and this machine has its keyboard and mouse.
    fn pause(&self, paused: bool) {
        if paused == self.viewer.paused() {
            return;
        }
        if paused {
            // While the host still listens.
            self.send(InputEvent::ReleaseAll);
        }
        self.viewer.pause(paused);
        media::process::stay_awake(!paused);
        let keys = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
        // SAFETY: plain calls for a window of this thread. Without the shortcut, the taskbar and
        // Tether's own window still bring the picture back.
        unsafe {
            if paused {
                let key = VK_Q.0.into();
                let _ = RegisterHotKey(Some(self.window), RESUME_KEY, keys, key);
            } else {
                let _ = UnregisterHotKey(Some(self.window), RESUME_KEY);
            }
        }
        self.paused_at.set(paused.then(Instant::now));
        window::minimise(self.window, paused);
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

    /// Follows the shortcut for the keyboard and mouse. The panel stays as it is, but no longer
    /// decides about them.
    fn toggle_mouse(&self) {
        if self.panel.get() != Opened::No {
            self.panel.set(Opened::Quietly);
        }
        self.toggle_taken();
        self.show_panel();
    }

    fn toggle_panel(&self) {
        let (panel, taken) = self.panel.get().toggled(self.taken.get());
        self.panel.set(panel);
        if taken == self.taken.get() {
            self.update_mode();
        } else {
            self.toggle_taken();
        }
        self.show_panel();
    }

    /// Tells the panel's thread what to draw.
    fn show_panel(&self) {
        let (_, over) = self.under_pointer();
        self.hovered.set(over);
        let open = self.panel.get() != Opened::No;
        self.viewer.panel.set(open, !self.taken.get(), over);
    }

    /// Whether the panel is at this point of the window for the mouse, and which button.
    fn on_panel(&self, x: i32, y: i32) -> (bool, Option<Button>) {
        if self.panel.get() == Opened::No || self.taken.get() {
            return (false, None);
        }
        Place::of(self.window).map_or((false, None), |place| {
            place.hit(x, y, self.viewer.panel.choice())
        })
    }

    fn under_pointer(&self) -> (bool, Option<Button>) {
        if self.panel.get() == Opened::No {
            return (false, None);
        }
        let mut at = POINT::default();
        // SAFETY: a plain call with a valid local.
        let known = unsafe { GetCursorPos(&mut at) }.is_ok();
        if !known || at_window(at) != self.window {
            return (false, None);
        }
        let origin = self.on_screen(0, 0);
        self.on_panel(at.x - origin.x, at.y - origin.y)
    }

    /// Notices that the pointer left the window, which sends no message then.
    fn check_hovered(&self) {
        if self.hovered.get().is_some() && self.under_pointer().1.is_none() {
            self.show_panel();
        }
    }

    fn mouse_on_panel(&self, message: u32, lparam: LPARAM) {
        let (x, y) = (low(lparam.0) as i16, high(lparam.0) as i16);
        // The place of a wheel message is on the screen instead.
        if matches!(message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
            return;
        }
        let (_, over) = self.on_panel(x.into(), y.into());
        if self.hovered.get() != over {
            self.show_panel();
        }
        match message {
            WM_LBUTTONDOWN => self.pressed.set(over),
            WM_LBUTTONUP => match self.pressed.take().filter(|b| over == Some(*b)) {
                Some(Button::Fullscreen) => window::toggle_fullscreen(self.window),
                Some(Button::Pause) => self.pause(true),
                Some(Button::Display) => self.viewer.next_display(),
                Some(Button::Stop) => window::finish(self.window.0 as isize),
                None => {}
            },
            _ => {}
        }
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
        self.viewer
            .pads
            .input_is(self.taken.get() && self.focused.get());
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

    /// Passes fingers and pens on. Returns whether this one is taken care of.
    fn touch(&self, message: u32, wparam: WPARAM) -> bool {
        let viewer = &self.viewer;
        let id = u32::from(low(wparam.0 as isize));
        let mut kind = PT_POINTER;
        let mut touch = POINTER_INFO::default();
        // SAFETY: the pointer of the current message, and valid locals.
        let known = unsafe {
            GetPointerType(id, &mut kind).is_ok() && GetPointerInfo(id, &mut touch).is_ok()
        };
        if !known || viewer.options.view_only || !viewer.takes_touch.load(Relaxed) {
            return false;
        }
        let origin = self.on_screen(0, 0);
        let at = touch.ptPixelLocation;
        let at = (at.x - origin.x, at.y - origin.y);
        let Some((x, y)) = self.position_in_window(at.0, at.1) else {
            return false;
        };
        let Some(link) = viewer.link() else {
            return false;
        };
        let mut fingers = self.fingers.get();
        let slot = fingers.iter().position(|finger| *finger == Some(id));
        if kind == PT_PEN {
            let mut pen = POINTER_PEN_INFO::default();
            // SAFETY: as above, and the pointer is a pen.
            let known = unsafe { GetPointerPenInfo(id, &mut pen) }.is_ok();
            if !known || self.on_panel(at.0, at.1).0 {
                return false;
            }
            let flags = touch.pointerFlags;
            link.inputs(&[
                InputEvent::Pen(Pen {
                    near: message != WM_POINTERLEAVE && flags.contains(POINTER_FLAG_INRANGE),
                    down: message != WM_POINTERLEAVE && flags.contains(POINTER_FLAG_INCONTACT),
                    barrel: pen.penFlags & PEN_FLAG_BARREL != 0,
                    eraser: pen.penFlags & (PEN_FLAG_INVERTED | PEN_FLAG_ERASER) != 0,
                    pressure: pen.pressure.min(Pen::MAX_PRESSURE.into()) as u16,
                    tilt: (
                        pen.tiltX.clamp(-90, 90) as i8,
                        pen.tiltY.clamp(-90, 90) as i8,
                    ),
                }),
                InputEvent::PenAt { x, y },
            ]);
            return true;
        }
        if kind != PT_TOUCH {
            return false;
        }
        let (slot, phase) = match (slot, message) {
            (None, WM_POINTERDOWN) => {
                if self.on_panel(at.0, at.1).0 {
                    return false;
                }
                let Some(free) = fingers.iter().position(Option::is_none) else {
                    return true;
                };
                fingers[free] = Some(id);
                (free, Phase::Down)
            }
            (Some(slot), WM_POINTERUPDATE) => (slot, Phase::Move),
            (Some(slot), WM_POINTERUP | WM_POINTERLEAVE) => {
                fingers[slot] = None;
                let is_canceled = touch.pointerFlags.contains(POINTER_FLAG_CANCELED);
                let phase = if is_canceled {
                    Phase::Cancel
                } else {
                    Phase::Up
                };
                (slot, phase)
            }
            _ => return false,
        };
        self.fingers.set(fingers);
        link.input(InputEvent::Touch {
            finger: slot as u8,
            phase,
            x,
            y,
        });
        true
    }

    /// Pastes files where they were dropped, with a click there first.
    fn dropped(&self, files: HDROP) {
        let viewer = self.viewer.clone();
        if !viewer.options.clipboard || viewer.options.view_only {
            viewer.notice("Files can be dropped here once the shared clipboard is on.");
            return;
        }
        let at = drops::take(self.window, files);
        let at = at.ok().and_then(|at| self.position_in_window(at.x, at.y));
        let Some((x, y)) = at else { return };
        std::thread::spawn(move || {
            std::thread::sleep(drops::HEARD);
            let Some(link) = viewer.link() else { return };
            let click = |down| InputEvent::Button {
                button: MouseButton::Left,
                down,
            };
            let key = |scan, down| InputEvent::Key {
                scan,
                extended: false,
                down,
            };
            link.inputs(&[InputEvent::MoveTo { x, y }, click(true), click(false)]);
            // Whatever was clicked needs a moment to come to the front.
            std::thread::sleep(Duration::from_millis(150));
            // Ctrl and V.
            link.inputs(&[
                key(0x1d, true),
                key(0x2f, true),
                key(0x2f, false),
                key(0x1d, false),
            ]);
        });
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
        self.mouse_on_panel(message, lparam);
        let options = &self.viewer.options;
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
                let delta = high(wparam.0 as isize) as i16;
                return self.send(InputEvent::Wheel {
                    horizontal: message == WM_MOUSEHWHEEL,
                    delta: if options.reverse_scroll {
                        delta.saturating_neg()
                    } else {
                        delta
                    },
                });
            }
            _ => return self.moved(lparam),
        };
        let button = if options.swap_buttons {
            swapped(button)
        } else {
            button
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
        let modifier = modifier(virtual_key);
        let held = self.modifiers.get();
        self.modifiers.set(if down {
            held | modifier
        } else {
            held & !modifier
        });
        if down && keys::is_shortcut(held) {
            match virtual_key {
                VK_Z => self.toggle_mouse(),
                VK_S => self.toggle_panel(),
                VK_D => self.viewer.next_display(),
                VK_O if self.viewer.has_windows.load(Relaxed) => {
                    self.viewer.change_window.notify_one();
                }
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
                // Not from within the hook, which has to be quick.
                VK_Q => window::pause(self.window.0 as isize, true),
                VK_W => window::finish(self.window.0 as isize),
                _ => return self.forward(key, held),
            }
            return true;
        }
        self.forward(key, held)
    }

    fn forward(&self, key: &KBDLLHOOKSTRUCT, held: u8) -> bool {
        let down = !key.flags.contains(LLKHF_UP);
        let (to_host, here) = if self.viewer.options.windows_keys {
            (true, false)
        } else {
            share_out(VIRTUAL_KEY(key.vkCode as u16), held, down)
        };
        if to_host && let Some(event) = keys::from_hook(key) {
            self.send(event);
        }
        if !to_host && held & ALT != 0 {
            // Otherwise the host sees Alt go down and up alone, and opens a menu.
            for down in [true, false] {
                self.send(InputEvent::Key {
                    scan: LEFT_CTRL,
                    extended: false,
                    down,
                });
            }
        }
        self.taken.get() && !here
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

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: (bool, bool) = (true, false);
    const HERE: (bool, bool) = (false, true);
    const BOTH: (bool, bool) = (true, true);

    #[test]
    fn shortcuts_of_windows_can_stay_here() {
        let [ctrl, alt, shift, win] = [VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN].map(modifier);
        for (key, held, expected) in [
            (VK_A, 0, HOST),
            (VK_TAB, 0, HOST),
            (VK_ESCAPE, shift, HOST),
            (VK_F4, alt, HOST),
            (VK_C, ctrl, HOST),
            (VK_LWIN, 0, HERE),
            (VK_RWIN, 0, HERE),
            (VK_E, win, HERE),
            (VK_S, win | shift, HERE),
            (VK_TAB, alt, HERE),
            (VK_TAB, modifier(VK_RMENU) | shift, HERE),
            (VK_ESCAPE, alt, HERE),
            (VK_ESCAPE, ctrl | shift, HERE),
            (VK_LMENU, 0, BOTH),
            (VK_RSHIFT, ctrl, BOTH),
        ] {
            assert_eq!(share_out(key, held, true), expected, "{key:?} with {held}");
            // Whoever saw it go down also sees it go up, whatever is held by then.
            assert_eq!(share_out(key, 0, false), BOTH);
        }
    }

    #[test]
    fn only_left_and_right_are_swapped() {
        assert_eq!(swapped(MouseButton::Left), MouseButton::Right);
        assert_eq!(swapped(MouseButton::Right), MouseButton::Left);
        assert_eq!(swapped(MouseButton::Middle), MouseButton::Middle);
        assert_eq!(swapped(MouseButton::Back), MouseButton::Back);
    }
}
