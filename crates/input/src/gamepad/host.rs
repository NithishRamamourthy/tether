//! The host's side: keeps the virtual pads as the viewer's are.
//!
//! Plugging one in can take seconds, so it happens on a thread of its own. That thread only ever
//! looks at the newest state. Nothing piles up, and programs see no difference, since they also
//! look at a pad only now and then.

use super::PadState;
use super::vigem::ViGEm;
use proto::wire::{Control, InputEvent, PadChange};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

type States = [Option<PadState>; InputEvent::PADS];

/// The driver refuses a new state while Windows has not picked up the one before.
const RETRY_INTERVAL: Duration = Duration::from_millis(4);
/// Windows may first have to set up a new pad.
const RETRY_LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum PadError {
    #[error("the gamepad driver is not installed")]
    NoDriver,
    #[error("this machine has as many gamepads as programs can see")]
    Full,
    #[error("the gamepad driver failed: {0}")]
    Driver(#[from] windows::core::Error),
    /// It can stay like that until a game starts.
    #[error("nothing reads the gamepad now")]
    Unread,
}

pub type Say = Arc<dyn Fn(Control) + Send + Sync>;

/// What makes virtual pads.
pub trait Bus {
    type Pad: VirtualPad;
    /// Rumble for it goes to `say`, as the viewer's pad number `number`.
    fn plug_in(&mut self, number: u8, playstation: bool, say: &Say) -> Result<Self::Pad, PadError>;
}

/// Unplugged when dropped.
pub trait VirtualPad {
    fn show(&mut self, state: &PadState) -> Result<(), PadError>;
}

#[derive(Default)]
struct Wanted {
    states: States,
    /// Nobody is there to let go, so do that for them.
    let_go: bool,
    changed: bool,
    ended: bool,
}

#[derive(Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    news: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The virtual pads of one session. They disappear when this is dropped, and the driver removes
/// them if the process dies.
pub struct Pads {
    shared: Arc<Shared>,
    say: Say,
    /// Started with the first pad.
    thread: Option<JoinHandle<()>>,
    let_go: bool,
}

impl Pads {
    /// `say` gets what the viewer should hear.
    pub fn new(say: impl Fn(Control) + Send + Sync + 'static) -> Self {
        Self {
            shared: Arc::default(),
            say: Arc::new(say),
            thread: None,
            let_go: false,
        }
    }

    pub fn apply(&mut self, pad: u8, change: PadChange) {
        let mut wanted = self.shared.lock();
        let Some(state) = wanted.states.get_mut(usize::from(pad)) else {
            return;
        };
        if change == PadChange::Gone {
            *state = None;
        } else {
            state.get_or_insert_default().apply(change);
        }
        wanted.changed = true;
        drop(wanted);
        self.shared.news.notify_one();
        if self.thread.is_none() {
            let (shared, say) = (self.shared.clone(), self.say.clone());
            // Without the thread, there are just no pads.
            self.thread = std::thread::Builder::new()
                .name("host gamepads".into())
                .spawn(move || run(&shared, Slots::new(ViGEm::default(), say)))
                .ok();
        }
    }

    /// While true, all pads look untouched.
    pub fn let_go(&mut self, let_go: bool) {
        if self.let_go != let_go {
            self.let_go = let_go;
            let mut wanted = self.shared.lock();
            wanted.let_go = let_go;
            wanted.changed = true;
            drop(wanted);
            self.shared.news.notify_one();
        }
    }
}

impl Drop for Pads {
    fn drop(&mut self) {
        self.shared.lock().ended = true;
        self.shared.news.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run<B: Bus>(shared: &Shared, mut slots: Slots<B>) {
    let mut settled = true;
    loop {
        let states = {
            let mut wanted = shared.lock();
            while !wanted.changed && !wanted.ended {
                wanted = if settled {
                    shared
                        .news
                        .wait(wanted)
                        .unwrap_or_else(PoisonError::into_inner)
                } else {
                    let waited = shared.news.wait_timeout(wanted, RETRY_INTERVAL);
                    wanted = waited.unwrap_or_else(PoisonError::into_inner).0;
                    break;
                };
            }
            if wanted.ended {
                return;
            }
            wanted.changed = false;
            if wanted.let_go {
                wanted.states.map(|pad| pad.map(PadState::untouched))
            } else {
                wanted.states
            }
        };
        settled = slots.update(&states, Instant::now());
    }
}

enum Slot<P> {
    Empty,
    /// There is no virtual pad for it. Trying again needs another plugging in.
    Refused,
    In {
        pad: P,
        playstation: bool,
        shown: Option<PadState>,
        failing_since: Option<Instant>,
    },
}

struct Slots<B: Bus> {
    bus: B,
    say: Say,
    slots: [Slot<B::Pad>; InputEvent::PADS],
}

impl<B: Bus> Slots<B> {
    fn new(bus: B, say: Say) -> Self {
        Self {
            bus,
            say,
            slots: std::array::from_fn(|_| Slot::Empty),
        }
    }

    /// Returns false if it should be called again soon, even without news.
    fn update(&mut self, wanted: &States, now: Instant) -> bool {
        let mut settled = true;
        for (number, (slot, wanted)) in (0..).zip(self.slots.iter_mut().zip(wanted)) {
            let Some(wanted) = wanted else {
                *slot = Slot::Empty;
                continue;
            };
            // Another controller has taken its place before we could look.
            if matches!(slot, Slot::In { playstation, .. } if *playstation != wanted.playstation) {
                *slot = Slot::Empty;
            }
            if let Slot::Empty = slot {
                *slot = match self.bus.plug_in(number, wanted.playstation, &self.say) {
                    Ok(pad) => Slot::In {
                        pad,
                        playstation: wanted.playstation,
                        shown: None,
                        failing_since: None,
                    },
                    Err(error) => {
                        refuse(&self.say, &error);
                        Slot::Refused
                    }
                };
            }
            let Slot::In {
                pad,
                shown,
                failing_since,
                ..
            } = slot
            else {
                continue;
            };
            if shown.as_ref() == Some(wanted) {
                continue;
            }
            match pad.show(wanted) {
                Ok(()) => {
                    *shown = Some(*wanted);
                    *failing_since = None;
                }
                Err(PadError::Unread) => {
                    *shown = None;
                    *failing_since = None;
                    settled = false;
                }
                Err(error) => {
                    // The driver may have taken it anyway, so nothing is certain now.
                    *shown = None;
                    let since = *failing_since.get_or_insert(now);
                    if now.saturating_duration_since(since) > RETRY_LIMIT {
                        refuse(&self.say, &error);
                        *slot = Slot::Refused;
                    } else {
                        settled = false;
                    }
                }
            }
        }
        settled
    }
}

fn refuse(say: &Say, error: &PadError) {
    say(match error {
        PadError::Full => Control::Notice(
            "Four gamepads are in use on the other device already. This one does nothing.".into(),
        ),
        PadError::NoDriver => Control::NoGamepad { installed: false },
        PadError::Driver(_) | PadError::Unread => Control::NoGamepad { installed: true },
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[derive(Default)]
    struct World {
        /// What programs see in each pad.
        pads: Vec<(u8, Option<PadState>)>,
        no_driver: bool,
        busy: bool,
        unread: bool,
        plugged: u32,
    }

    type Handle = Arc<Mutex<World>>;

    struct FakeBus(Handle);
    struct FakePad(Handle, u8);

    impl Bus for FakeBus {
        type Pad = FakePad;
        fn plug_in(&mut self, number: u8, _: bool, _: &Say) -> Result<FakePad, PadError> {
            let mut world = self.0.lock().unwrap();
            if world.no_driver {
                return Err(PadError::NoDriver);
            }
            world.pads.push((number, None));
            world.plugged += 1;
            Ok(FakePad(self.0.clone(), number))
        }
    }

    impl VirtualPad for FakePad {
        fn show(&mut self, state: &PadState) -> Result<(), PadError> {
            let mut world = self.0.lock().unwrap();
            if world.unread {
                return Err(PadError::Unread);
            }
            if world.busy {
                return Err(windows::core::Error::empty().into());
            }
            let mine = world.pads.iter_mut().find(|(n, _)| *n == self.1);
            mine.unwrap().1 = Some(*state);
            Ok(())
        }
    }

    impl Drop for FakePad {
        fn drop(&mut self) {
            self.0.lock().unwrap().pads.retain(|(n, _)| *n != self.1);
        }
    }

    fn slots() -> (Handle, Slots<FakeBus>, mpsc::Receiver<Control>) {
        let world = Handle::default();
        let (say, said) = mpsc::channel();
        let say: Say = Arc::new(move |message| say.send(message).unwrap());
        (world.clone(), Slots::new(FakeBus(world), say), said)
    }

    const PRESSED: PadState = PadState {
        buttons: 0x1000,
        triggers: (0, 200),
        left: (100, 0),
        right: (0, 0),
        playstation: false,
    };

    #[test]
    fn pads_come_change_and_go() {
        let (world, mut slots, said) = slots();
        let now = Instant::now();
        assert!(slots.update(&[None, Some(PRESSED), None, None], now));
        assert_eq!(world.lock().unwrap().pads, [(1, Some(PRESSED))]);
        let untouched = PadState::default();
        slots.update(&[Some(PRESSED), Some(untouched), None, None], now);
        let expected = [(1, Some(untouched)), (0, Some(PRESSED))];
        assert_eq!(world.lock().unwrap().pads, expected);
        slots.update(&[None; 4], now);
        assert!(world.lock().unwrap().pads.is_empty());
        slots.update(&[Some(PRESSED); 4], now);
        drop(slots);
        assert!(world.lock().unwrap().pads.is_empty());
        assert!(said.try_recv().is_err());
    }

    #[test]
    fn without_the_driver_the_viewer_hears_it_once_per_plugging_in() {
        let (world, mut slots, said) = slots();
        world.lock().unwrap().no_driver = true;
        for _ in 0..3 {
            assert!(slots.update(&[Some(PRESSED), None, None, None], Instant::now()));
        }
        let missing = Control::NoGamepad { installed: false };
        assert_eq!(said.try_iter().collect::<Vec<_>>(), [missing]);
        // It was installed in the meantime.
        world.lock().unwrap().no_driver = false;
        slots.update(&[None; 4], Instant::now());
        slots.update(&[Some(PRESSED), None, None, None], Instant::now());
        assert_eq!(world.lock().unwrap().pads, [(0, Some(PRESSED))]);
    }

    #[test]
    fn a_busy_driver_gets_the_state_later() {
        let (world, mut slots, said) = slots();
        let start = Instant::now();
        let wanted = [Some(PRESSED), None, None, None];
        slots.update(&wanted, start);
        world.lock().unwrap().busy = true;
        let let_go = [Some(PadState::default()), None, None, None];
        assert!(!slots.update(&let_go, start));
        world.lock().unwrap().busy = false;
        assert!(slots.update(&let_go, start + RETRY_INTERVAL));
        assert_eq!(world.lock().unwrap().pads, [(0, let_go[0])]);

        world.lock().unwrap().busy = true;
        assert!(!slots.update(&wanted, start));
        assert!(slots.update(&wanted, start + RETRY_LIMIT * 2));
        assert!(world.lock().unwrap().pads.is_empty());
        let refused = Control::NoGamepad { installed: true };
        assert_eq!(said.try_iter().collect::<Vec<_>>(), [refused]);
    }

    #[test]
    fn a_controller_of_the_other_kind_is_plugged_in_anew() {
        let (world, mut slots, said) = slots();
        let now = Instant::now();
        let sony = PadState {
            playstation: true,
            ..PRESSED
        };
        slots.update(&[Some(PRESSED), None, None, None], now);
        slots.update(&[Some(sony), None, None, None], now);
        assert_eq!(world.lock().unwrap().pads, [(0, Some(sony))]);
        assert_eq!(world.lock().unwrap().plugged, 2);
        // While nobody touches it, it is still the same one.
        slots.update(&[Some(sony.untouched()), None, None, None], now);
        assert_eq!(world.lock().unwrap().pads, [(0, Some(sony.untouched()))]);
        assert_eq!(world.lock().unwrap().plugged, 2);
        assert!(said.try_recv().is_err());
    }

    #[test]
    fn a_pad_that_nothing_reads_stays() {
        let (world, mut slots, said) = slots();
        let start = Instant::now();
        world.lock().unwrap().unread = true;
        for hours in 0..3 {
            let now = start + Duration::from_secs(3600 * hours);
            assert!(!slots.update(&[Some(PRESSED), None, None, None], now));
        }
        // A game starts.
        world.lock().unwrap().unread = false;
        assert!(slots.update(&[Some(PRESSED), None, None, None], start));
        assert_eq!(world.lock().unwrap().pads, [(0, Some(PRESSED))]);
        assert_eq!(world.lock().unwrap().plugged, 1);
        assert!(said.try_recv().is_err());
    }

    #[test]
    fn a_silent_viewer_lets_go_and_the_pads_leave_with_the_session() {
        let (world, slots, _said) = slots();
        let shared = Arc::<Shared>::default();
        let mut pads = Pads {
            shared: shared.clone(),
            say: Arc::new(|_| {}),
            thread: Some(std::thread::spawn(move || run(&shared, slots))),
            let_go: false,
        };
        let expect = |state: Option<PadState>| {
            let start = Instant::now();
            let seen = || world.lock().unwrap().pads.first().and_then(|(_, s)| *s);
            while seen() != state {
                assert!(start.elapsed() < Duration::from_secs(5), "{:?}", seen());
                std::thread::yield_now();
            }
        };
        let stick = PadChange::Stick {
            right: false,
            x: 9,
            y: 0,
        };
        pads.apply(9, stick); // No such pad.
        pads.apply(0, stick);
        let held = Some(PadState {
            left: (9, 0),
            ..Default::default()
        });
        expect(held);
        pads.let_go(true);
        expect(Some(PadState::default()));
        // It was only a gap in the network.
        pads.let_go(false);
        expect(held);
        world.lock().unwrap().busy = true;
        pads.apply(0, PadChange::Buttons(0));
        pads.apply(0, PadChange::Triggers { left: 1, right: 0 });
        std::thread::sleep(RETRY_INTERVAL * 3);
        world.lock().unwrap().busy = false;
        expect(Some(PadState {
            left: (9, 0),
            triggers: (1, 0),
            ..Default::default()
        }));
        drop(pads);
        let world = world.lock().unwrap();
        assert!(world.pads.is_empty());
        assert_eq!(world.plugged, 1);
    }
}
