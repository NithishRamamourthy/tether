//! Who has the mouse, and what this computer does with it.
//!
//! ```text
//! hook thread:   this computer's hands -> its own programs, or the other computer
//! apply thread:  the other computer's hands -> the programs here
//! ```
//!
//! At any time one of the two computers has the mouse and the keyboard, whichever hands move them.
//! That one also notices when the pointer runs into the edge between the two, and then hands both
//! over. The other one keeps everything that its hands do from its own programs.

use crate::layout::{Monitors, Side};
use crate::wire::{Message, STEPS};
use crate::{Now, Options, hands};
use input::Injector;
use proto::wire::InputEvent;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// How far one has to push against the edge, in units of 1/96 inch.
const PUSH: f32 = 90.0;
/// A pause this long starts the push anew.
const PUSH_BREAK: Duration = Duration::from_millis(300);
/// For so long, the pointer is where we have put it, even if Windows has yet to move it.
const RECENT: Duration = Duration::from_millis(100);
const MONITORS_AGE: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(50);

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct State {
    /// Whether input here is for this computer. Until the pointer crosses for the first time,
    /// that is so on both.
    has_mouse: bool,
    /// The pointer has crossed at least once.
    met: bool,
    pub paused: bool,
    /// The edge of this desktop where the other computer is.
    pub neighbour: Option<Side>,
    pub options: Options,
    push: Push,
}

#[derive(Default)]
struct Push {
    way: f32,
    at: Option<Instant>,
}

impl Push {
    /// Takes in one movement against the edge. Returns whether that is enough now.
    fn further(&mut self, by: f32, at: Instant) -> bool {
        if self.at.is_none_or(|last| at - last > PUSH_BREAK) {
            self.way = 0.0;
        }
        self.at = Some(at);
        self.way += by;
        self.way >= PUSH
    }
}

/// What the apply thread should do.
pub(crate) enum Order {
    Do(Message),
    /// The mouse has gone: nothing that the other hands hold may stay down.
    LetGo,
    End,
}

pub(crate) struct Desk {
    pub state: Mutex<State>,
    to_other: UnboundedSender<Message>,
    orders: Sender<Order>,
    /// Something in [`Desk::now`] may be new.
    pub changed: Notify,
    /// The window that hides the pointer. It belongs to the hook thread.
    pub cover: AtomicIsize,
}

impl Desk {
    pub fn new(
        options: Options,
        to_other: UnboundedSender<Message>,
    ) -> (Arc<Self>, Receiver<Order>) {
        let (orders, receiver) = channel();
        let desk = Self {
            state: Mutex::new(State {
                has_mouse: true,
                met: false,
                paused: false,
                neighbour: None,
                options,
                push: Push::default(),
            }),
            to_other,
            orders,
            changed: Notify::new(),
            cover: AtomicIsize::new(0),
        };
        (Arc::new(desk), receiver)
    }

    pub fn now(&self) -> Now {
        let state = lock(&self.state);
        Now {
            paused: state.paused,
            there: state.met.then_some(!state.has_mouse),
            // Seen from there, this computer is on the opposite side.
            side: state.neighbour.map(Side::opposite),
        }
    }

    pub fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    /// Whether the hands at this computer work on the other one.
    pub fn is_away(&self) -> bool {
        let state = lock(&self.state);
        !state.has_mouse && !state.paused
    }

    pub fn send(&self, event: InputEvent) {
        let _ = self.to_other.send(Message::Input(event));
    }

    pub fn tell(&self, message: Message) {
        let _ = self.to_other.send(message);
    }

    /// Hands the mouse over if a movement from `from` to `to` crosses the edge.
    pub fn crosses(&self, monitors: &Monitors, from: POINT, to: POINT) -> bool {
        {
            let mut state = lock(&self.state);
            let Some(side) = state.neighbour.filter(|_| state.has_mouse && !state.paused) else {
                return false;
            };
            let Some((too_far, at)) = monitors.beyond(from, to, side) else {
                state.push = Push::default();
                return false;
            };
            let way = too_far as f32 * 96.0 / dpi(from);
            let is_enough = !state.options.push || state.push.further(way, Instant::now());
            // What is being dragged cannot come along.
            if !is_enough || is_button_held() || state.options.stay_in_games && is_in_game() {
                return false;
            }
            self.hand_over(&mut state, at);
        }
        self.gone();
        true
    }

    /// Hands the mouse over without any edge, for a shortcut. Returns whether it was here.
    pub fn give(&self) -> bool {
        const MIDDLE: u16 = 32768;
        {
            let mut state = lock(&self.state);
            if !state.has_mouse || state.paused || state.neighbour.is_none() {
                return false;
            }
            self.hand_over(&mut state, MIDDLE);
        }
        self.gone();
        true
    }

    /// The message goes out under the lock, so that nothing which comes next can overtake it.
    fn hand_over(&self, state: &mut State, at: u16) {
        state.push = Push::default();
        state.has_mouse = false;
        state.met = true;
        self.tell(Message::Enter { at });
    }

    /// The mouse has just left this computer.
    fn gone(&self) {
        self.order(Order::LetGo);
        hands::hide_pointer(self.cover.load(Relaxed));
        self.changed.notify_one();
    }

    /// Takes the mouse back to where the user's hands are. Returns whether it was away.
    pub fn take(&self) -> bool {
        {
            let mut state = lock(&self.state);
            if state.has_mouse {
                return false;
            }
            state.has_mouse = true;
            self.tell(Message::Take);
        }
        self.back();
        true
    }

    fn back(&self) {
        hands::show_pointer(self.cover.load(Relaxed));
        self.changed.notify_one();
    }

    /// Lets everybody use their own mouse for a while, or shares again.
    pub fn pause(&self, paused: bool, tell: bool) {
        {
            let mut state = lock(&self.state);
            if state.paused == paused {
                return;
            }
            state.paused = paused;
            // Afterwards both start with their own.
            state.has_mouse = true;
            state.met = false;
            if tell {
                self.tell(Message::Pause(paused));
            }
        }
        self.order(Order::LetGo);
        self.back();
    }
}

pub(crate) fn pointer() -> Option<POINT> {
    let mut at = POINT::default();
    // SAFETY: a valid local. It fails while another desktop is on the screen.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some(at)
}

/// Whether the program in front hides the pointer, and wants bare movements.
fn is_pointer_hidden() -> bool {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a structure that states its size.
    unsafe { GetCursorInfo(&mut info) }.is_ok() && info.flags.0 == 0
}

pub(crate) fn dpi(at: POINT) -> f32 {
    let (mut x, mut y) = (96, 96);
    // SAFETY: valid locals, which stay at 96 if it fails.
    let _ = unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y)
    };
    x.max(1) as f32
}

fn is_button_held() -> bool {
    let buttons = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2];
    // SAFETY: plain calls.
    buttons
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0)
}

/// Whether the program in front fills its display and holds on to the pointer, as games do and
/// films do not.
fn is_in_game() -> bool {
    let mut window = RECT::default();
    let mut clip = RECT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut class = [0u16; 32];
    // SAFETY: plain calls with valid locals. A window that is gone makes them fail.
    unsafe {
        let front = GetForegroundWindow();
        let monitor = MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST);
        if GetWindowRect(front, &mut window).is_err()
            || !GetMonitorInfoW(monitor, &mut info).as_bool()
        {
            return false;
        }
        let length = GetClassNameW(front, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        // The desktop itself fills the display as well.
        if window != info.rcMonitor || class == "Progman" || class == "WorkerW" {
            return false;
        }
        let whole = [SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|which| GetSystemMetrics(which));
        let is_held = GetClipCursor(&mut clip).is_ok()
            && [clip.right - clip.left, clip.bottom - clip.top] != whole;
        is_held || is_pointer_hidden()
    }
}

/// Does here what the hands at the other computer do, until it is told to end.
pub(crate) fn apply(desk: &Desk, orders: &Receiver<Order>) {
    // Without a raised priority it still works.
    let _ = media::process::raise_priority();
    hands::count_real_pixels();
    let mut desktop = host::desktop::Follower::default();
    // Lets go of everything when dropped.
    let mut injector = Injector::default();
    let mut motion = Motion::default();
    loop {
        let order = match orders.recv_timeout(TICK) {
            Ok(order) => order,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        desktop.follow();
        let message = match order {
            Order::Do(message) => message,
            Order::LetGo => {
                injector.release_all();
                continue;
            }
            Order::End => return,
        };
        match message {
            // It may still be on its way when the mouse has already left.
            Message::Input(_) if desk.is_away() || lock(&desk.state).paused => {}
            Message::Input(InputEvent::MoveBy { dx, dy }) => {
                motion.go(desk, &mut injector, dx, dy);
            }
            Message::Input(event) => injector.apply(event, RECT::default()),
            Message::Enter { at } => {
                let side = {
                    let mut state = lock(&desk.state);
                    state.has_mouse = true;
                    state.met = true;
                    state.push = Push::default();
                    state.neighbour
                };
                desk.back();
                motion = Motion::default();
                if let Some(entry) = side.and_then(|side| motion.monitors().entry(side, at)) {
                    injector.move_to(entry.x, entry.y);
                    motion.at = Some((entry.x as f32, entry.y as f32, Instant::now()));
                }
            }
            Message::Take => {
                let had = {
                    let mut state = lock(&desk.state);
                    state.met = true;
                    std::mem::replace(&mut state.has_mouse, false)
                };
                injector.release_all();
                if had {
                    desk.gone();
                }
            }
            Message::Neighbour(side) => {
                lock(&desk.state).neighbour = Some(side);
                desk.changed.notify_one();
            }
            Message::Pause(paused) => desk.pause(paused, false),
            Message::Alive => {}
        }
    }
}

/// Moves the pointer as the other hands say.
#[derive(Default)]
struct Motion {
    monitors: Option<(Monitors, Instant)>,
    /// Where we have put the pointer, with the fractions that Windows does not know.
    at: Option<(f32, f32, Instant)>,
}

impl Motion {
    fn monitors(&mut self) -> &Monitors {
        let now = Instant::now();
        let fresh = |(_, at): &(Monitors, Instant)| now - *at < MONITORS_AGE;
        let old = self.monitors.take().filter(fresh);
        &self
            .monitors
            .insert(old.unwrap_or_else(|| (Monitors::now(), now)))
            .0
    }

    fn go(&mut self, desk: &Desk, injector: &mut Injector, dx: i16, dy: i16) {
        let recent = self.at.filter(|(.., at)| at.elapsed() < RECENT);
        let Some((x, y)) = recent
            .map(|(x, y, _)| (x, y))
            .or_else(|| pointer().map(|at| (at.x as f32, at.y as f32)))
        else {
            return;
        };
        let from = POINT {
            x: x.floor() as i32,
            y: y.floor() as i32,
        };
        let scale = dpi(from) / 96.0 / STEPS;
        let (dx, dy) = (f32::from(dx) * scale, f32::from(dy) * scale);
        if is_pointer_hidden() {
            self.at = None;
            let whole = |by: f32| by.round().clamp(-32768.0, 32767.0) as i16;
            let (dx, dy) = (whole(dx), whole(dy));
            return injector.apply(InputEvent::MoveBy { dx, dy }, RECT::default());
        }
        let (x, y) = (x + dx, y + dy);
        let to = POINT {
            x: x.floor() as i32,
            y: y.floor() as i32,
        };
        let monitors = self.monitors();
        if desk.crosses(monitors, from, to) {
            self.at = None;
            return;
        }
        let place = monitors.nearest(to);
        // At an edge the fraction is of no use.
        let keep =
            |wanted: f32, pixel: i32, got: i32| if pixel == got { wanted } else { got as f32 };
        self.at = Some((
            keep(x, to.x, place.x),
            keep(y, to.y, place.y),
            Instant::now(),
        ));
        injector.move_to(place.x, place.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    #[test]
    fn a_push_needs_a_way_and_no_break() {
        let start = Instant::now();
        let mut push = Push::default();
        let ms = Duration::from_millis;
        assert!(!push.further(50.0, start));
        assert!(push.further(50.0, start + ms(100)));
        let mut push = Push::default();
        assert!(!push.further(50.0, start));
        assert!(!push.further(50.0, start + ms(500)));
        assert!(push.further(200.0, start + ms(2000)));
    }

    #[test]
    fn only_one_computer_has_the_mouse_after_it_has_crossed() {
        let options = Options {
            push: false,
            stay_in_games: false,
        };
        let (sender, mut sent) = unbounded_channel();
        let (desk, _orders) = Desk::new(options, sender);
        assert_eq!(desk.now().there, None);
        assert!(!desk.take(), "it is here already");
        {
            let mut state = lock(&desk.state);
            state.has_mouse = false;
            state.met = true;
        }
        assert!(desk.is_away());
        assert_eq!(desk.now().there, Some(true));
        desk.pause(true, true);
        assert!(!desk.is_away());
        assert_eq!(sent.try_recv(), Ok(Message::Pause(true)));
        desk.pause(false, false);
        assert_eq!(desk.now().there, None);
        lock(&desk.state).has_mouse = false;
        assert!(desk.take());
        assert_eq!(sent.try_recv(), Ok(Message::Take));
        assert!(!desk.give(), "nobody knows where to");
        lock(&desk.state).neighbour = Some(Side::Left);
        assert!(desk.give() && desk.is_away());
        assert_eq!(sent.try_recv(), Ok(Message::Enter { at: 32768 }));
        assert!(sent.try_recv().is_err());
    }
}
