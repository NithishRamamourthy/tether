//! Who has the mouse, and what this computer does with it.
//!
//! ```text
//! hook thread:   this computer's hands -> its own programs, or another computer
//! apply thread:  other computers' hands -> the programs here, or the one that has the mouse
//! ```
//!
//! At any time one of the computers has the mouse and the keyboard, whichever hands move them.
//! That one also notices when the pointer runs into the edge to another one, and then hands both
//! over. The others keep everything that their hands do from their own programs.
//!
//! Several others stand around this computer, one at each side, and everything between two of them
//! goes through here. Each of them believes that there are only the two of us, so it may be an
//! older version, a phone or a TV.

use crate::layout::Monitors;
use crate::{Now, Options, field, hands};
use input::Injector;
use input::gamepad::watch::Motors;
use proto::mouse::{Message, STEPS, Side};
use proto::wire::InputEvent;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;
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

/// Another computer, for as long as the connection lives.
pub(crate) struct Other {
    pub number: u32,
    pub name: String,
    pub options: Options,
    pub to: UnboundedSender<Message>,
    /// For what may get lost.
    pub link: Option<net::Connection>,
    /// The edge of this desktop where it is.
    side: Option<Side>,
    /// The pointer has crossed at least once. Until then, it uses its own mouse.
    met: bool,
    /// How our gamepads should shake for the programs there.
    motors: Motors,
}

#[derive(Default)]
pub(crate) struct State {
    /// The one that has the mouse. `None` while it is here.
    away: Option<u32>,
    /// The one that had it before.
    last: Option<u32>,
    paused: bool,
    others: Vec<Other>,
    push: Push,
}

impl State {
    fn other(&mut self, number: u32) -> Option<&mut Other> {
        self.others.iter_mut().find(|other| other.number == number)
    }

    fn tell(&mut self, number: u32, message: Message) {
        if let Some(other) = self.other(number) {
            let _ = other.to.send(message);
        }
    }

    /// The message goes out under the lock, so that nothing which comes next can overtake it.
    fn hand_over(&mut self, number: u32, at: u16) {
        self.push = Push::default();
        self.away = Some(number);
        self.last = Some(number);
        if let Some(other) = self.other(number) {
            other.met = true;
        }
        self.tell(number, Message::Enter { at });
    }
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
    Do(u32, Message),
    /// The mouse has gone: nothing that other hands hold may stay down.
    LetGo,
    End,
}

pub(crate) struct Desk {
    state: Mutex<State>,
    orders: Sender<Order>,
    count: AtomicU32,
    /// Something in [`Desk::now`] may be new.
    changed: watch::Sender<()>,
    /// The window that hides the pointer. It belongs to the hook thread.
    pub cover: AtomicIsize,
    /// The one where dragged files are let go.
    pub field: AtomicIsize,
}

impl Desk {
    pub fn new() -> (Arc<Self>, Receiver<Order>) {
        let (orders, receiver) = channel();
        let desk = Self {
            state: Mutex::default(),
            orders,
            count: AtomicU32::new(0),
            changed: watch::Sender::new(()),
            cover: AtomicIsize::new(0),
            field: AtomicIsize::new(0),
        };
        (Arc::new(desk), receiver)
    }

    /// Lets another computer take part until [`Desk::leave`]. Returns its number here.
    pub fn join(
        &self,
        name: String,
        options: Options,
        to: UnboundedSender<Message>,
        link: Option<net::Connection>,
    ) -> u32 {
        let number = self.count.fetch_add(1, Relaxed);
        let mut state = lock(&self.state);
        if state.paused {
            let _ = to.send(Message::Pause(true));
        }
        state.others.push(Other {
            number,
            name,
            options,
            to,
            link,
            side: None,
            met: false,
            motors: Motors::default(),
        });
        number
    }

    /// If the mouse was there, it comes back.
    pub fn leave(&self, number: u32) {
        let was_there = {
            let mut state = lock(&self.state);
            state.others.retain(|other| other.number != number);
            state.away.take_if(|away| *away == number).is_some()
        };
        self.order(Order::LetGo);
        if was_there {
            self.back();
        }
    }

    pub fn news(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn now(&self, number: u32) -> Now {
        let mut state = lock(&self.state);
        let (paused, away) = (state.paused, state.away);
        let other = state.other(number);
        Now {
            paused,
            there: other
                .as_ref()
                .filter(|other| other.met)
                .map(|_| away == Some(number)),
            // Seen from there, this computer is on the opposite side.
            side: other.and_then(|other| other.side).map(Side::opposite),
        }
    }

    pub fn name(&self, number: u32) -> String {
        let mut state = lock(&self.state);
        let other = state.other(number);
        other.map(|other| other.name.clone()).unwrap_or_default()
    }

    pub fn options_are(&self, number: u32, options: Options) {
        if let Some(other) = lock(&self.state).other(number) {
            other.options = options;
        }
    }

    pub fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    pub fn is_paused(&self) -> bool {
        lock(&self.state).paused
    }

    /// Whether the hands at this computer work on another one.
    pub fn is_away(&self) -> bool {
        let state = lock(&self.state);
        state.away.is_some() && !state.paused
    }

    /// To the one that has the mouse.
    pub fn send(&self, event: InputEvent) {
        let mut state = lock(&self.state);
        if let Some(away) = state.away {
            state.tell(away, Message::Input(event));
        }
    }

    /// The other one is at this side of the desktop here.
    pub fn place(&self, number: u32, side: Side, tell: bool) {
        let mut state = lock(&self.state);
        if let Some(other) = state.other(number) {
            other.side = Some(side);
        }
        if tell {
            state.tell(number, Message::Neighbour(side.opposite()));
        }
        drop(state);
        self.changed.send_replace(());
    }

    /// Where the gamepads here should work, and how they should shake.
    pub fn pads_go_to(&self) -> Option<(u32, net::Connection, Motors)> {
        let mut state = lock(&self.state);
        let away = state.away.filter(|_| !state.paused)?;
        let other = state.other(away).filter(|other| other.options.pads)?;
        Some((away, other.link.clone()?, other.motors))
    }

    pub fn motors_are(&self, number: u32, motors: Motors) {
        if let Some(other) = lock(&self.state).other(number) {
            other.motors = motors;
        }
    }

    /// Hands the mouse over if a movement from `from` to `to` crosses an edge.
    pub fn crosses(&self, monitors: &Monitors, from: POINT, to: POINT) -> bool {
        {
            let mut state = lock(&self.state);
            if state.away.is_some() || state.paused {
                return false;
            }
            let reached = state.others.iter().find_map(|other| {
                let (too_far, at) = monitors.beyond(from, to, other.side?)?;
                Some((other.number, other.options, too_far, at))
            });
            let Some((number, options, too_far, at)) = reached else {
                state.push = Push::default();
                return false;
            };
            let way = too_far as f32 * 96.0 / dpi(from);
            let is_enough = !options.push || state.push.further(way, Instant::now());
            // What is being dragged cannot come along, but files can be let go here.
            let is_held = is_button_held();
            if is_held && options.files && field::is_dragging_files() {
                field::ask(self, number, at, from);
            }
            if !is_enough || is_held || options.stay_in_games && is_in_game() {
                return false;
            }
            state.hand_over(number, at);
        }
        self.gone();
        true
    }

    /// Hands the mouse over without a movement, at this part of the edge: to the one with this
    /// number, or else to the one that had it before. Returns whether that was possible.
    pub fn give(&self, number: Option<u32>, at: u16) -> bool {
        {
            let mut state = lock(&self.state);
            if state.away.is_some() || state.paused {
                return false;
            }
            let wanted = number.or(state.last);
            let mut placed = state.others.iter().filter(|other| other.side.is_some());
            let exact = placed.clone().find(|other| Some(other.number) == wanted);
            // Files are for one of them only.
            let next = exact.or_else(|| placed.next().filter(|_| number.is_none()));
            let Some(number) = next.map(|other| other.number) else {
                return false;
            };
            state.hand_over(number, at);
        }
        self.gone();
        true
    }

    /// The mouse has just left this computer.
    fn gone(&self) {
        self.order(Order::LetGo);
        hands::hide_pointer(self.cover.load(Relaxed));
        self.changed.send_replace(());
    }

    /// Takes the mouse back to where the user's hands are. Returns whether it was away.
    pub fn take(&self) -> bool {
        {
            let mut state = lock(&self.state);
            let Some(away) = state.away.take() else {
                return false;
            };
            state.tell(away, Message::Take);
        }
        self.back();
        true
    }

    fn back(&self) {
        hands::show_pointer(self.cover.load(Relaxed));
        self.changed.send_replace(());
    }

    /// The pointer comes in from the other one. Returns the side where that is.
    fn enters(&self, number: u32) -> Option<Side> {
        let side = {
            let mut state = lock(&self.state);
            // It still had a mouse of its own, and comes while another one has ours.
            if let Some(away) = state.away.take_if(|away| *away != number) {
                state.tell(away, Message::Take);
            }
            state.away = None;
            state.push = Push::default();
            let other = state.other(number)?;
            other.met = true;
            other.side
        };
        self.back();
        side
    }

    /// The other one wants the mouse where its hands are. Returns whether it was here.
    fn taken(&self, number: u32) -> bool {
        let mut state = lock(&self.state);
        let Some(other) = state.other(number) else {
            return false;
        };
        other.met = true;
        let had = state.away.replace(number);
        state.last = Some(number);
        if let Some(had) = had.filter(|had| *had != number) {
            state.tell(had, Message::Take);
        }
        had.is_none()
    }

    /// Where input goes that comes from the hands at another one: `true` if it is for here.
    /// It may still be on its way when the mouse has already left.
    fn is_for_here(&self, from: u32, event: InputEvent) -> bool {
        let mut state = lock(&self.state);
        match state.away {
            _ if state.paused => false,
            None => true,
            Some(away) => {
                if away != from {
                    state.tell(away, Message::Input(event));
                }
                false
            }
        }
    }

    /// Lets everybody use their own mouse for a while, or shares again. `by` knows already.
    pub fn pause(&self, paused: bool, by: Option<u32>) {
        {
            let mut state = lock(&self.state);
            if state.paused == paused {
                return;
            }
            state.paused = paused;
            // Afterwards all start with their own.
            state.away = None;
            for other in &mut state.others {
                other.met = false;
                if by != Some(other.number) {
                    let _ = other.to.send(Message::Pause(paused));
                }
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

/// Does here what the hands at other computers do, until it is told to end.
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
        let (number, message) = match order {
            Order::Do(number, message) => (number, message),
            Order::LetGo => {
                injector.release_all();
                continue;
            }
            Order::End => return,
        };
        match message {
            Message::Input(event) if !desk.is_for_here(number, event) => {}
            Message::Input(InputEvent::MoveBy { dx, dy }) => {
                motion.go(desk, &mut injector, dx, dy);
            }
            Message::Input(event) => injector.apply(event, RECT::default()),
            Message::Enter { at } => {
                let side = desk.enters(number);
                motion = Motion::default();
                if let Some(entry) = side.and_then(|side| motion.monitors().entry(side, at)) {
                    injector.move_to(entry.x, entry.y);
                    motion.at = Some((entry.x as f32, entry.y as f32, Instant::now()));
                }
            }
            Message::Take => {
                injector.release_all();
                if desk.taken(number) {
                    desk.gone();
                }
            }
            Message::Neighbour(side) => desk.place(number, side, false),
            Message::Pause(paused) => desk.pause(paused, Some(number)),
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

    fn options() -> Options {
        Options {
            push: false,
            stay_in_games: false,
            files: false,
            pads: false,
        }
    }

    #[test]
    fn only_one_computer_has_the_mouse_after_it_has_crossed() {
        let (sender, mut sent) = unbounded_channel();
        let (desk, _orders) = Desk::new();
        let one = desk.join("PC".into(), options(), sender, None);
        assert_eq!(desk.now(one).there, None);
        assert!(!desk.take(), "it is here already");
        assert!(!desk.give(None, 32768), "nobody knows where to");
        assert!(desk.taken(one) && desk.is_away());
        assert_eq!(desk.now(one).there, Some(true));
        desk.pause(true, None);
        assert!(!desk.is_away());
        assert_eq!(sent.try_recv(), Ok(Message::Pause(true)));
        desk.pause(false, Some(one));
        assert_eq!(desk.now(one).there, None);
        desk.taken(one);
        assert!(desk.take());
        assert_eq!(sent.try_recv(), Ok(Message::Take));
        desk.place(one, Side::Left, true);
        assert_eq!(sent.try_recv(), Ok(Message::Neighbour(Side::Right)));
        assert!(desk.give(None, 32768) && desk.is_away());
        assert_eq!(sent.try_recv(), Ok(Message::Enter { at: 32768 }));
        desk.leave(one);
        assert!(!desk.is_away(), "the connection is gone");
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn hands_at_one_computer_work_on_another_one_through_this_one() {
        let (desk, _orders) = Desk::new();
        let mut all = [Side::Left, Side::Right].map(|side| {
            let (sender, sent) = unbounded_channel();
            let number = desk.join("PC".into(), options(), sender, None);
            desk.place(number, side, false);
            (number, sent)
        });
        let [(left, at_left), (right, at_right)] = &mut all;
        let (left, right) = (*left, *right);
        let key = InputEvent::Key {
            scan: 30,
            extended: false,
            down: true,
        };
        assert!(desk.is_for_here(left, key));
        assert!(desk.give(Some(right), 7));
        assert_eq!(at_right.try_recv(), Ok(Message::Enter { at: 7 }));
        assert!(!desk.is_for_here(left, key));
        assert_eq!(at_right.try_recv(), Ok(Message::Input(key)));
        assert!(!desk.is_for_here(right, key), "it was still on its way");
        desk.send(key);
        assert_eq!(at_right.try_recv(), Ok(Message::Input(key)));

        // Somebody at the left one pulls the mouse there, although it never was here since.
        assert!(!desk.taken(left));
        assert_eq!(at_right.try_recv(), Ok(Message::Take));
        assert_eq!(desk.now(left).there, Some(true));
        assert_eq!(desk.now(right).there, Some(false));
        // The right one still thinks that it has a mouse of its own, and comes over the edge.
        assert_eq!(desk.enters(right), Some(Side::Right));
        assert_eq!(at_left.try_recv(), Ok(Message::Take));
        assert!(!desk.is_away());

        desk.pause(true, Some(left));
        assert_eq!(at_right.try_recv(), Ok(Message::Pause(true)));
        assert!(at_left.try_recv().is_err() && at_right.try_recv().is_err());
        let (sender, mut sent) = unbounded_channel();
        desk.join("TV".into(), options(), sender, None);
        assert_eq!(sent.try_recv(), Ok(Message::Pause(true)));
    }
}
