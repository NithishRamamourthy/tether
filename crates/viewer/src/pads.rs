//! Sends this machine's gamepads to the host, while the viewer has the input, and runs their
//! motors as the host's programs want.

use crate::link::Link;
use crate::{Viewer, lock};
use input::gamepad::PadState;
use input::gamepad::xinput::{Source, XInput};
use proto::wire::{InputEvent, PadChange};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const COUNT: usize = InputEvent::PADS;

/// Pads report every 1 to 8 ms, so this adds about a millisecond.
const POLL: Duration = Duration::from_millis(2);
/// Sticks tremble all the time. Without a pressed button, this many changes are enough.
const MOVE_INTERVAL: Duration = Duration::from_millis(4);
/// While the pads are not sent, only to notice that this changes.
const IDLE_POLL: Duration = Duration::from_millis(20);
const NO_PAD_POLL: Duration = Duration::from_millis(100);
/// Windows takes long to look into an empty slot, so look into one at a time.
const SCAN_INTERVAL: Duration = Duration::from_millis(300);
/// Gives a host on this machine the time to mark a pad as its own.
const SETTLE: Duration = Duration::from_millis(200);

/// In front of words that the user should read, but that say nothing about the connection.
pub const NOTE: &str = "Note: ";

type Motors = [(u8, u8); COUNT];

/// What the other threads say about gamepads.
#[derive(Default)]
pub struct Pads {
    has_input: AtomicBool,
    motors: Mutex<Motors>,
    told: AtomicBool,
}

impl Pads {
    /// Whether keyboard and mouse go to the host. The pads follow them. Called on the window's
    /// thread, so it must never wait.
    pub fn input_is(&self, has_input: bool) {
        self.has_input.store(has_input, Relaxed);
    }

    pub fn rumble(&self, pad: u8, motors: (u8, u8)) {
        if let Some(pad) = lock(&self.motors).get_mut(usize::from(pad)) {
            *pad = motors;
        }
    }

    /// Why the host has no pad for ours, in words for the user, but only the first time.
    pub fn problem(&self, installed: bool) -> Option<&'static str> {
        if self.told.swap(true, Relaxed) {
            return None;
        }
        Some(if installed {
            "Note: Your controller does not work on the other device, because the gamepad driver \
             there did not accept it."
        } else {
            "Note: Your controller does not work on the other device, because the gamepad driver \
             is not installed there. Tether on that device shows where to get it."
        })
    }
}

/// Runs until the viewer ends.
pub fn run(viewer: &Viewer) {
    // Without a raised priority it still works.
    let _ = media::process::raise_priority();
    let mut watcher = Watcher::new(XInput);
    let mut link: Option<Arc<Link>> = None;
    while !viewer.stopping() {
        let current = viewer.link();
        if link.as_ref().map(Arc::as_ptr) != current.as_ref().map(Arc::as_ptr) {
            // A new session knows no pads.
            watcher.sent = Default::default();
            *lock(&viewer.pads.motors) = Motors::default();
            link = current;
        }
        let has_input = link.is_some() && viewer.pads.has_input.load(Relaxed);
        let motors = *lock(&viewer.pads.motors);
        let events = watcher.step(Instant::now(), has_input, &motors);
        if let Some(link) = &link
            && !events.is_empty()
        {
            link.inputs(&events);
        }
        std::thread::sleep(watcher.pause(has_input));
    }
}

struct Watcher<S: Source> {
    source: S,
    /// Since when there is a pad in each slot.
    found: [Option<Instant>; COUNT],
    scanned: Option<Instant>,
    next_scan: usize,
    /// What the host was told of each pad, and when that last changed.
    sent: [Option<(PadState, Instant)>; COUNT],
    /// What the motors do now.
    motors: Motors,
}

impl<S: Source> Watcher<S> {
    fn new(source: S) -> Self {
        Self {
            source,
            found: Default::default(),
            scanned: None,
            next_scan: 0,
            sent: Default::default(),
            motors: Default::default(),
        }
    }

    fn pause(&self, has_input: bool) -> Duration {
        if self.found.iter().all(Option::is_none) {
            NO_PAD_POLL
        } else if has_input {
            POLL
        } else {
            IDLE_POLL
        }
    }

    /// Looks at the pads, and returns what to send.
    fn step(&mut self, now: Instant, has_input: bool, motors: &Motors) -> Vec<InputEvent> {
        self.scan(now);
        let mut events = Vec::new();
        for index in 0..COUNT {
            let slot = index as u8;
            let state = self.found[index].and_then(|since| {
                let state = self.source.read(slot);
                if state.is_none() {
                    self.found[index] = None;
                    self.motors[index] = PadState::STILL;
                }
                state.filter(|_| now.saturating_duration_since(since) >= SETTLE)
            });
            events.extend(self.changes(index, state, has_input, now));

            let wanted = if has_input && state.is_some() {
                motors[index]
            } else {
                PadState::STILL
            };
            if self.found[index].is_some() && self.motors[index] != wanted {
                self.motors[index] = wanted;
                self.source.rumble(slot, wanted);
            }
        }
        events
    }

    /// Looks into one slot, for a pad that is new or that turns out to be virtual.
    fn scan(&mut self, now: Instant) {
        if self
            .scanned
            .is_some_and(|at| now.saturating_duration_since(at) < SCAN_INTERVAL)
        {
            return;
        }
        self.scanned = Some(now);
        let index = self.next_scan;
        self.next_scan = (index + 1) % COUNT;
        let slot = index as u8;
        if self.source.is_virtual(slot) {
            self.found[index] = None;
        } else if self.found[index].is_none() && self.source.read(slot).is_some() {
            self.found[index] = Some(now);
        }
    }

    fn changes(
        &mut self,
        index: usize,
        state: Option<PadState>,
        has_input: bool,
        now: Instant,
    ) -> Vec<InputEvent> {
        let pad = index as u8;
        let sent = self.sent[index];
        let state = match (state, sent) {
            (None, None) => return Vec::new(),
            (None, Some(_)) => {
                self.sent[index] = None;
                let change = PadChange::Gone;
                return vec![InputEvent::Pad { pad, change }];
            }
            // The host's programs keep the pad, but nobody touches it.
            (Some(_), Some(_)) if !has_input => PadState::default(),
            (Some(_), None) if !has_input => return Vec::new(),
            (Some(state), _) => state,
        };
        if has_input
            && let Some((known, at)) = sent
            && known.buttons == state.buttons
            && now.saturating_duration_since(at) < MOVE_INTERVAL
        {
            return Vec::new();
        }
        let events = state.changes(sent.map(|(state, _)| state).as_ref(), pad);
        if !events.is_empty() {
            self.sent[index] = Some((state, now));
        }
        events
    }
}

impl<S: Source> Drop for Watcher<S> {
    /// Motors run on until someone stops them.
    fn drop(&mut self) {
        for (slot, motors) in (0..).zip(self.motors) {
            if motors != PadState::STILL {
                self.source.rumble(slot, PadState::STILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct Table {
        pads: [Option<PadState>; COUNT],
        ours: [bool; COUNT],
        motors: Motors,
        reads_of_empty: u32,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<Table>>);

    impl Source for Fake {
        fn read(&mut self, slot: u8) -> Option<PadState> {
            let mut table = self.0.borrow_mut();
            let state = table.pads[usize::from(slot)];
            table.reads_of_empty += u32::from(state.is_none());
            state
        }
        fn is_virtual(&mut self, slot: u8) -> bool {
            self.0.borrow().ours[usize::from(slot)]
        }
        fn rumble(&mut self, slot: u8, motors: (u8, u8)) {
            self.0.borrow_mut().motors[usize::from(slot)] = motors;
        }
    }

    struct Scene {
        table: Rc<RefCell<Table>>,
        watcher: Watcher<Fake>,
        now: Instant,
        has_input: bool,
        motors: Motors,
    }

    impl Scene {
        fn new() -> Self {
            let fake = Fake::default();
            Self {
                table: fake.0.clone(),
                watcher: Watcher::new(fake),
                now: Instant::now(),
                has_input: true,
                motors: Motors::default(),
            }
        }

        /// Runs for a while as the thread would, and returns all events.
        fn pass(&mut self, time: Duration) -> Vec<InputEvent> {
            let end = self.now + time;
            let mut all = Vec::new();
            while self.now < end {
                all.extend(self.watcher.step(self.now, self.has_input, &self.motors));
                self.now += self.watcher.pause(self.has_input);
            }
            all
        }

        fn set(&self, slot: usize, state: Option<PadState>) {
            self.table.borrow_mut().pads[slot] = state;
        }
    }

    fn held() -> PadState {
        PadState {
            buttons: 0x1000,
            left: (20000, 0),
            ..Default::default()
        }
    }

    fn event(pad: u8, change: PadChange) -> InputEvent {
        InputEvent::Pad { pad, change }
    }

    const LONG: Duration = Duration::from_secs(2);
    const STICK: PadChange = PadChange::Stick {
        right: false,
        x: 20000,
        y: 0,
    };
    const MIDDLE: PadChange = PadChange::Stick {
        right: false,
        x: 0,
        y: 0,
    };

    #[test]
    fn a_pad_is_found_sent_once_and_removed() {
        let mut scene = Scene::new();
        assert!(scene.pass(LONG).is_empty());
        scene.set(2, Some(held()));
        let expected = [
            event(2, STICK),
            event(2, PadChange::Buttons(held().buttons)),
        ];
        assert_eq!(scene.pass(LONG), expected);
        assert!(scene.pass(LONG).is_empty());
        scene.set(2, None);
        assert_eq!(scene.pass(LONG), [event(2, PadChange::Gone)]);
    }

    #[test]
    fn empty_slots_are_rarely_looked_into() {
        let mut scene = Scene::new();
        scene.set(0, Some(held()));
        scene.pass(Duration::from_secs(10));
        assert!(scene.table.borrow().reads_of_empty < 40);
    }

    #[test]
    fn losing_the_input_lets_go_and_getting_it_back_sends_what_is_held() {
        let mut scene = Scene::new();
        scene.set(0, Some(held()));
        scene.has_input = false;
        assert!(scene.pass(LONG).is_empty());
        scene.has_input = true;
        let press = [
            event(0, STICK),
            event(0, PadChange::Buttons(held().buttons)),
        ];
        assert_eq!(scene.pass(LONG), press);
        // At once, even right after the last change.
        scene.has_input = false;
        let let_go = [event(0, MIDDLE), event(0, PadChange::Buttons(0))];
        assert_eq!(scene.pass(POLL), let_go);
        assert!(scene.pass(LONG).is_empty());
        scene.has_input = true;
        assert_eq!(scene.pass(LONG), press);
        // A new connection.
        scene.watcher.sent = Default::default();
        assert_eq!(scene.pass(LONG), press);
    }

    #[test]
    fn buttons_go_at_once_and_trembling_sticks_less_often() {
        let mut scene = Scene::new();
        scene.set(0, Some(PadState::default()));
        scene.pass(LONG);
        let mut moves = 0;
        for n in 0..500 {
            let left = (n % 7, 0);
            scene.set(
                0,
                Some(PadState {
                    left,
                    ..Default::default()
                }),
            );
            moves += scene.pass(POLL).len();
        }
        assert!((150..=250).contains(&moves), "{moves}");
        scene.set(0, Some(held()));
        let button = event(0, PadChange::Buttons(held().buttons));
        assert_eq!(scene.pass(POLL), [event(0, STICK), button]);
        let released = PadState {
            buttons: 0,
            ..held()
        };
        scene.set(0, Some(released));
        assert_eq!(scene.pass(POLL), [event(0, PadChange::Buttons(0))]);
    }

    #[test]
    fn virtual_pads_are_not_sent_back() {
        let mut scene = Scene::new();
        scene.set(1, Some(held()));
        scene.table.borrow_mut().ours[1] = true;
        assert!(scene.pass(LONG).is_empty());
        // The mark may also come late.
        scene.table.borrow_mut().ours[1] = false;
        scene.pass(LONG);
        scene.table.borrow_mut().ours[1] = true;
        assert_eq!(scene.pass(LONG), [event(1, PadChange::Gone)]);
    }

    #[test]
    fn motors_run_only_with_the_input_and_never_on_their_own() {
        let mut scene = Scene::new();
        scene.set(0, Some(held()));
        scene.pass(LONG);
        scene.motors[0] = (200, 10);
        scene.pass(POLL);
        assert_eq!(scene.table.borrow().motors[0], (200, 10));
        scene.has_input = false;
        scene.pass(POLL);
        assert_eq!(scene.table.borrow().motors[0], PadState::STILL);
        scene.has_input = true;
        scene.pass(LONG);
        assert_eq!(scene.table.borrow().motors[0], (200, 10));
        let table = scene.table.clone();
        drop(scene);
        assert_eq!(table.borrow().motors[0], PadState::STILL);
    }

    #[test]
    fn a_problem_is_told_once_and_marked_as_a_note() {
        let pads = Pads::default();
        assert!(pads.problem(false).is_some_and(|p| p.starts_with(NOTE)));
        assert!(pads.problem(false).is_none());
        assert!(
            Pads::default()
                .problem(true)
                .is_some_and(|p| p.starts_with(NOTE))
        );
    }
}
