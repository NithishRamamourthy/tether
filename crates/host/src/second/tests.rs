//! Viewers come, go, return and crash in any order, on displays that are only pretended.

use super::*;
use crate::screens::Original;
use monitor::MonitorError;
use std::collections::HashSet;

type Shown = Vec<(Name, Mode)>;

/// What Windows and the two guard processes know.
#[derive(Debug, Default)]
struct World {
    /// How many virtual displays the driver has.
    count: usize,
    offered: Vec<Mode>,
    real: Shown,
    real_is_on: bool,
    virtuals: Shown,
    /// The virtual display in the place of the real ones.
    first: Option<Name>,
    /// The real part of the layout that Windows returns to after a restart.
    saved: Shown,
    /// What the guard of the virtual displays has heard.
    guarded: Vec<Name>,
    /// What the guard of the real displays has noted, while it runs.
    noted: Option<Shown>,
    removed: HashSet<Name>,
}

impl World {
    fn detach(&mut self, name: &Name) {
        self.guarded.retain(|n| n != name);
        let before = self.virtuals.len();
        self.virtuals.retain(|(n, _)| n != name);
        if self.virtuals.len() == before {
            return;
        }
        if self.first == Some(*name) {
            (self.first, self.real_is_on) = (None, true);
        }
        if self.virtuals.is_empty() && self.noted.is_none() {
            self.saved = self.real.clone();
        }
    }

    /// Windows returns to its saved layout by itself.
    fn drop_virtuals(&mut self) {
        self.virtuals.clear();
        (self.first, self.real_is_on) = (None, true);
    }

    fn restore(&mut self, layout: Shown, keep: &[Name]) {
        self.real = layout;
        (self.first, self.real_is_on) = (None, true);
        self.virtuals.retain(|(name, _)| keep.contains(name));
        self.noted = None;
    }

    fn free(&self, taken: &[Name]) -> Option<Name> {
        let used = |name: &Name| self.virtuals.iter().any(|(n, _)| n == name);
        let mut all = (0..self.count).map(|n| name(5 + n));
        all.find(|name| !used(name) && !taken.contains(name))
    }
}

#[derive(Clone, Debug)]
struct Fake(Arc<Mutex<World>>);

#[derive(Debug)]
struct FakeWish(Fake, Name);

impl Wish for FakeWish {
    fn is_wanted(&self) -> bool {
        lock(&self.0.0).removed.contains(&self.1)
    }
}

#[derive(Debug)]
struct FakeOriginal(Fake, Shown);

impl Original for FakeOriginal {
    fn restore(&mut self, keep: &[Name]) -> Result<()> {
        lock(&self.0.0).restore(self.1.clone(), keep);
        Ok(())
    }
}

impl Screens for Fake {
    fn is_installed(&self) -> bool {
        self.count() > 0
    }

    fn install(&self, _: Mode) -> Result<()> {
        Err(SecondError::Refused)
    }

    fn count(&self) -> usize {
        lock(&self.0).count
    }

    fn attached(&self) -> Vec<Name> {
        lock(&self.0).virtuals.iter().map(|&(n, _)| n).collect()
    }

    fn attach(&self, mode: Mode, taken: &[Name]) -> Result<(Name, Box<dyn Wish>)> {
        let mut world = lock(&self.0);
        let mode = monitor::nearest(mode, &world.offered).ok_or(MonitorError::NoSuchMode(mode))?;
        let name = world.free(taken).ok_or(MonitorError::NoneFree)?;
        world.removed.remove(&name);
        world.guarded.push(name);
        world.virtuals.push((name, mode));
        Ok((name, Box::new(FakeWish(self.clone(), name))))
    }

    fn attach_again(&self, name: &Name, mode: Mode) -> Result<()> {
        lock(&self.0).virtuals.push((*name, mode));
        Ok(())
    }

    fn detach(&self, name: &Name) -> Result<()> {
        lock(&self.0).detach(name);
        Ok(())
    }

    fn find(&self, index: u32) -> Result<Name> {
        Ok(lock(&self.0).real[index as usize].0)
    }

    fn current_mode(&self, name: &Name) -> Option<Mode> {
        let world = lock(&self.0);
        let real = world.real.iter().filter(|_| world.real_is_on);
        let mut all = real.chain(&world.virtuals);
        all.find(|(n, _)| n == name).map(|&(_, mode)| mode)
    }

    fn modes(&self, _: &Name) -> Vec<Mode> {
        vec![mode(2560, 1440, 144), mode(1920, 1080, 60)]
    }

    fn note(&self) -> Result<Box<dyn Original>> {
        let mut world = lock(&self.0);
        assert!(world.noted.is_none() && world.real_is_on);
        world.noted = Some(world.real.clone());
        Ok(Box::new(FakeOriginal(self.clone(), world.real.clone())))
    }

    fn switch(&self, name: &Name, mode: Mode) -> Result<()> {
        let mut world = lock(&self.0);
        assert!(world.noted.is_some(), "changed without a guard");
        let shown = world.real.iter_mut().find(|(n, _)| n == name);
        shown.unwrap().1 = mode;
        Ok(())
    }

    fn attach_alone(&self, mode: Mode, taken: &[Name]) -> Result<Name> {
        let mut world = lock(&self.0);
        assert!(world.noted.is_some(), "changed without a guard");
        if !world.offered.contains(&mode) {
            return Err(MonitorError::NoSuchMode(mode).into());
        }
        let name = world.free(taken).ok_or(MonitorError::NoneFree)?;
        world.virtuals.push((name, mode));
        (world.first, world.real_is_on) = (Some(name), false);
        Ok(name)
    }
}

fn mode(width: u32, height: u32, hz: u32) -> Mode {
    Mode::new(width, height, hz).unwrap()
}

fn name(number: usize) -> Name {
    let mut name = [0; 32];
    let text = format!(r"\\.\DISPLAY{number}");
    for (to, from) in name.iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
    name
}

fn device(digit: char) -> Device {
    Device {
        id: digit.to_string().repeat(64).parse().unwrap(),
        name: digit.to_string(),
    }
}

/// Two real displays, and a driver with `count` virtual ones that lacks one size.
fn start(count: usize) -> (Fake, State) {
    let real = vec![
        (name(1), mode(2560, 1440, 144)),
        (name(2), mode(1920, 1080, 60)),
    ];
    let world = World {
        count,
        offered: vec![
            mode(2880, 1800, 90),
            mode(1920, 1080, 60),
            mode(1920, 1200, 60),
        ],
        saved: real.clone(),
        real,
        real_is_on: true,
        ..World::default()
    };
    let fake = Fake(Arc::new(Mutex::new(world)));
    let state = State::new(Arc::new(fake.clone()));
    (fake, state)
}

const LAPTOP: (u32, u32, u32) = (2880, 1800, 90);
const TV: (u32, u32, u32) = (1920, 1080, 60);

fn size((width, height, hz): (u32, u32, u32)) -> Mode {
    mode(width, height, hz)
}

/// The process is gone without cleaning up. The guards do that, in either order.
fn crash(fake: &Fake, state: State, real_first: bool) {
    std::mem::forget(state);
    let mut world = lock(&fake.0);
    let real = |world: &mut World| {
        if let Some(layout) = world.noted.take() {
            world.restore(layout, &[]);
        }
    };
    if real_first {
        real(&mut world);
    }
    for name in world.guarded.clone() {
        world.detach(&name);
    }
    real(&mut world);
}

fn assert_as_before(fake: &Fake) {
    let (before, _state) = start(0);
    let (world, before) = (lock(&fake.0), lock(&before.0));
    assert!(world.real_is_on);
    assert_eq!(world.real, before.real);
    assert_eq!(world.saved, before.real);
    assert!(world.virtuals.is_empty() && world.guarded.is_empty());
    assert!(world.noted.is_none() && world.first.is_none());
}

#[test]
fn each_device_has_its_own_monitor() {
    let (fake, mut state) = start(4);
    let [a, b, c] = ['a', 'b', 'c'].map(device);
    let at_a = state.open(&a, size(LAPTOP)).unwrap();
    let at_b = state.open(&b, size(TV)).unwrap();
    assert_ne!(at_a.name, at_b.name);
    assert_eq!((&at_a.notice, &at_b.notice), (&None, &None));
    // One that only looks never touches what belongs to the others.
    state.end(c.id);
    // It returns within the time that it has, to the same display.
    let left = state.leave(a.id).unwrap();
    assert_eq!(state.open(&a, size(LAPTOP)).unwrap(), at_a);
    state.expire(a.id, left);
    assert_eq!(fake.attached(), [at_a.name, at_b.name]);
    state.end(a.id);
    assert_eq!(fake.attached(), [at_b.name]);
    let left = state.leave(b.id).unwrap();
    state.expire(b.id, left);
    assert_as_before(&fake);
    assert!(state.leave(b.id).is_none());
}

#[test]
fn a_single_display_goes_to_the_first_who_is_here() {
    let (fake, mut state) = start(1);
    let [a, b] = ['a', 'b'].map(device);
    let at_a = state.open(&a, size(LAPTOP)).unwrap();
    let error = state.open(&b, size(TV)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "this machine has only one extra display, and a uses it"
    );
    // Nobody waits for one who has left.
    let left = state.leave(a.id).unwrap();
    assert_eq!(state.open(&b, size(TV)).unwrap().name, at_a.name);
    state.expire(a.id, left);
    assert_eq!(fake.attached(), [at_a.name]);
    drop(state);
    assert_as_before(&fake);
}

#[test]
fn when_all_are_taken_it_says_by_whom() {
    let (_fake, mut state) = start(2);
    for digit in ['b', 'a'] {
        state.open(&device(digit), size(TV)).unwrap();
    }
    let error = state.open(&device('c'), size(TV)).unwrap_err();
    assert!(matches!(error, SecondError::AllTaken(who) if who == "a, b"));
}

#[test]
fn a_leftover_of_a_crash_is_used_again() {
    let (fake, mut state) = start(1);
    lock(&fake.0).virtuals.push((name(5), size(TV)));
    state.open(&device('a'), size(LAPTOP)).unwrap();
    assert_eq!(lock(&fake.0).virtuals, [(name(5), size(LAPTOP))]);
}

#[test]
fn a_missing_size_gets_the_nearest_and_a_word_about_it() {
    let (_fake, mut state) = start(4);
    let wanted = mode(2048, 1280, 60);
    let opened = state.open(&device('a'), wanted).unwrap();
    let notice = opened.notice.clone().unwrap();
    assert!(notice.contains("2048x1280") && notice.contains("1920x1200 at 60 Hz"));
    // It is the same display when the viewer returns and asks for the same.
    assert_eq!(state.open(&device('a'), wanted).unwrap(), opened);
}

#[test]
fn a_person_removes_one_and_windows_drops_all() {
    let (fake, mut state) = start(4);
    let [a, b] = ['a', 'b'].map(device);
    let at_a = state.open(&a, size(LAPTOP)).unwrap().name;
    let at_b = state.open(&b, size(TV)).unwrap().name;
    lock(&fake.0).drop_virtuals();
    // Another one comes before they have noticed, and gets neither of theirs.
    let at_c = state.open(&device('c'), size(TV)).unwrap().name;
    assert!(![at_a, at_b].contains(&at_c));
    lock(&fake.0).removed.insert(at_a);
    assert!(!state.bring_back(a.id));
    assert!(state.bring_back(b.id));
    assert!(!state.bring_back(device('d').id));
    assert_eq!(fake.attached(), [at_c, at_b]);
    drop(state);
    assert_as_before(&fake);
}

#[test]
fn a_stand_in_and_a_second_monitor_side_by_side() {
    let (fake, mut state) = start(4);
    let [a, b, c] = ['a', 'b', 'c'].map(device);
    let second = state.open(&a, size(TV)).unwrap().name;
    // The real display cannot do this, so a virtual one stands in.
    assert!(state.match_to(&b, 0, size(LAPTOP)).stands_in);
    assert!(!lock(&fake.0).real_is_on);
    assert!(fake.attached().contains(&second));
    let third = state.open(&c, size(TV)).unwrap().name;
    // Who came first decides about the size.
    let notice = state.match_to(&device('d'), 0, size(TV)).notice.unwrap();
    assert!(notice.contains("while b is connected"));
    state.end(a.id);
    state.end(b.id);
    assert!(lock(&fake.0).real_is_on);
    assert_eq!(fake.attached(), [third]);
    state.end(c.id);
    assert_as_before(&fake);
}

#[test]
fn a_viewer_learns_who_has_the_display_that_would_stand_in() {
    let (fake, mut state) = start(1);
    let [a, b] = ['a', 'b'].map(device);
    let second = state.open(&a, size(TV)).unwrap().name;
    let outcome = state.match_to(&b, 0, size(LAPTOP));
    assert!(!outcome.stands_in);
    assert!(outcome.notice.unwrap().contains("and a uses it"));
    assert_eq!(fake.attached(), [second]);
    // What the real display can do needs no virtual one.
    let outcome = state.match_to(&b, 0, size(TV));
    assert_eq!(outcome, Default::default());
    assert_eq!(fake.current_mode(&name(1)), Some(size(TV)));
    // The layout with the changed size must not become the usual one.
    state.end(a.id);
    state.end(b.id);
    assert_as_before(&fake);
}

/// Small and always the same, so that a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: u64) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit) as usize
    }
}

fn check(fake: &Fake, state: &State) {
    let world = lock(&fake.0);
    let taken = state.taken();
    let distinct: HashSet<_> = taken.iter().collect();
    assert_eq!(distinct.len(), taken.len(), "two share a display");
    assert!(taken.len() <= world.count);
    for (name, _) in &world.virtuals {
        assert!(taken.contains(name), "nobody's display");
        assert!(world.guarded.contains(name) || world.first == Some(*name));
    }
    assert_eq!(world.noted.is_some(), state.matched.get().is_some());
    let (before, _state) = start(0);
    let usual = lock(&before.0).real.clone();
    assert_eq!(world.saved, usual, "a changed layout was saved");
    if world.noted.is_none() {
        assert!(world.real_is_on);
        assert_eq!(world.real, usual);
    }
}

#[test]
fn any_order_leaves_everything_as_before() {
    let devices = ['a', 'b', 'c', 'd', 'e'].map(device);
    let sizes = [
        size(LAPTOP),
        size(TV),
        mode(2048, 1280, 60),
        mode(2560, 1440, 144),
    ];
    for seed in 1..=3000 {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
        let count = [1, 2, 4][dice.below(3)];
        let (fake, mut state) = start(count);
        let mut left = Vec::new();
        for _ in 0..40 {
            let device = &devices[dice.below(5)];
            let size = sizes[dice.below(4)];
            match dice.below(9) {
                0 | 1 => {
                    let result = state.open(device, size);
                    assert_eq!(result.is_ok(), state.displays.get(device.id).is_some());
                }
                2 | 3 => {
                    state.match_to(device, dice.below(2) as u32, size);
                }
                4 => state.end(device.id),
                5 => left.extend(state.leave(device.id).map(|l| (device.id, l))),
                6 if !left.is_empty() => {
                    let (id, l) = left.swap_remove(dice.below(left.len() as u64));
                    state.expire(id, l);
                }
                7 => {
                    let owned = state.displays.get(device.id).map(|d| d.name);
                    if let Some(name) = owned {
                        let mut world = lock(&fake.0);
                        world.removed.insert(name);
                        let guarded = world.guarded.clone();
                        world.detach(&name);
                        world.guarded = guarded;
                    }
                }
                _ => {
                    lock(&fake.0).drop_virtuals();
                    for device in &devices {
                        state.bring_back(device.id);
                    }
                }
            }
            check(&fake, &state);
        }
        match dice.below(3) {
            0 => crash(&fake, state, true),
            1 => crash(&fake, state, false),
            _ => drop(state),
        }
        assert_as_before(&fake);
    }
}
