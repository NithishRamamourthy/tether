use super::*;
use crate::config::Shortcut;
use std::path::PathBuf;
use std::sync::Mutex;

/// Writes down what it is told, and takes only so many strokes.
#[derive(Default)]
struct Fake {
    told: Mutex<Vec<String>>,
    strokes: Mutex<Vec<Stroke>>,
    /// Refuses strokes after this many, but not those that come one by one.
    takes: Option<usize>,
    time: Mutex<Duration>,
    /// Each opening takes this long.
    slow: Duration,
    /// Really waits, to have a shortcut that is still running.
    gate: Option<Mutex<std::sync::mpsc::Receiver<()>>>,
}

impl Performer for Fake {
    fn open(&self, target: &Target) -> Result<(), String> {
        if let Some(gate) = &self.gate {
            let _ = gate.lock().unwrap().recv();
        }
        self.told
            .lock()
            .unwrap()
            .push(format!("open {}", target.file));
        *self.time.lock().unwrap() += self.slow;
        if target.file.contains("missing") {
            return Err("The PC could not open it".into());
        }
        Ok(())
    }

    fn send(&self, strokes: &[Stroke]) -> usize {
        let takes = self.takes.filter(|_| strokes.len() > 1);
        let taken = takes.unwrap_or(usize::MAX).min(strokes.len());
        self.strokes.lock().unwrap().extend(&strokes[..taken]);
        taken
    }

    fn wait(&self, time: Duration) {
        *self.time.lock().unwrap() += time;
    }

    fn now(&self) -> Duration {
        *self.time.lock().unwrap()
    }

    fn power(&self, action: PowerAction) -> Result<(), String> {
        self.told.lock().unwrap().push(format!("{action:?}"));
        Ok(())
    }
}

/// What is still down at the end.
fn down(strokes: &[Stroke]) -> Vec<Stroke> {
    let mut down = Vec::new();
    for stroke in strokes {
        match *stroke {
            Stroke::Key(key, true) => down.push(Stroke::Key(key, false)),
            Stroke::Letter(letter, true) => down.push(Stroke::Letter(letter, false)),
            up => down.retain(|key| *key != up),
        }
    }
    down
}

struct Place(PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn source(name: &str, config: &Config, fake: Fake) -> (Keys, Arc<Fake>, Place) {
    let folder = std::env::temp_dir().join(format!("tether-keys-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    config.save(&folder).unwrap();
    let fake = Arc::new(fake);
    let keys = Keys {
        config: Arc::new(Current::new(folder.clone())),
        performer: fake.clone(),
        busy: Arc::default(),
    };
    (keys, fake, Place(folder))
}

fn config(steps: Vec<Step>) -> Config {
    Config {
        shortcuts: vec![Shortcut {
            id: "a".into(),
            name: "Work".into(),
            icon: "no such icon".into(),
            steps,
        }],
        ..Config::default()
    }
}

#[test]
fn a_shortcut_runs_its_steps_in_order() {
    let steps = vec![
        Step::Open("notepad".into()),
        Step::Wait(500),
        Step::Keys("Ctrl+S".into()),
        Step::Text("a\n€😀\u{7}".into()),
    ];
    let (mut keys, fake, _place) = source("order", &config(steps), Fake::default());
    keys.act(Action::Key("a".into())).unwrap();
    assert_eq!(*fake.told.lock().unwrap(), ["open notepad"]);
    assert_eq!(*fake.time.lock().unwrap(), Duration::from_millis(500));
    let strokes = fake.strokes.lock().unwrap();
    assert_eq!(
        strokes[..4],
        [
            Stroke::Key(0x11, true),
            Stroke::Key(0x53, true),
            Stroke::Key(0x53, false),
            Stroke::Key(0x11, false),
        ]
    );
    // One letter, Enter, one letter, and one of two halves. A bell is not typed.
    assert_eq!(strokes.len(), 4 + 2 * 5);
    assert_eq!(strokes[6], Stroke::Key(keys::ENTER, true));
    assert_eq!(down(&strokes), []);
}

#[test]
fn the_phone_sees_names_and_no_steps() {
    let steps = vec![Step::Open(r"D:\private".into())];
    let (mut keys, _, _place) = source("read", &config(steps), Fake::default());
    let told = keys.read();
    assert_eq!(
        told,
        json!({"keys":[{"id":"a","name":"Work","icon":"star"}],"lock":true,"power":false})
    );
}

#[test]
fn unknown_shortcuts_and_mistakes_are_told_without_paths() {
    let steps = vec![Step::Open(r"D:\missing".into()), Step::Keys("F5".into())];
    let (mut keys, fake, _place) = source("mistakes", &config(steps), Fake::default());
    for id in ["", "b", "../a", r"D:\missing"] {
        assert!(keys.act(Action::Key(id.into())).is_err());
    }
    assert!(fake.told.lock().unwrap().is_empty());
    let words = keys.act(Action::Key("a".into())).unwrap_err();
    assert!(words.contains("Step 1") && !words.contains("missing"));
    assert!(fake.strokes.lock().unwrap().is_empty());
    // Its turn is over, so it can be pressed again.
    assert!(
        keys.act(Action::Key("a".into()))
            .unwrap_err()
            .contains("Step 1")
    );
}

#[test]
fn nothing_runs_if_any_step_makes_no_sense() {
    let wait = |ms| Step::Wait(ms);
    let open = || Step::Open("notepad".into());
    for steps in [
        vec![],
        vec![open(), Step::Keys("nonsense".into())],
        vec![open(), Step::Open("shell:startup".into())],
        vec![open(), wait(29_000), wait(2_000)],
        vec![open(), wait(u32::MAX), wait(u32::MAX)],
        vec![open(), Step::Text("a".repeat(MAX_TEXT + 1))],
        vec![wait(1); MAX_STEPS + 1],
    ] {
        assert!(prepare(&steps).is_err(), "{steps:?}");
    }
    assert!(prepare(&vec![wait(1); MAX_STEPS]).is_ok());
}

#[test]
fn it_ends_after_its_time() {
    let steps = vec![Step::Open("notepad".into()); 10];
    let fake = Fake {
        slow: Duration::from_secs(8),
        ..Fake::default()
    };
    let result = run(&prepare(&steps).unwrap(), &fake);
    assert!(result.is_err());
    assert_eq!(fake.told.lock().unwrap().len(), 4);
}

#[test]
fn no_key_stays_down() {
    for takes in 0..=6 {
        let fake = Fake {
            takes: Some(takes),
            ..Fake::default()
        };
        let result = press(&[0x11, 0x10, 0x53], &fake);
        assert_eq!(result.is_ok(), takes == 6);
        assert_eq!(down(&fake.strokes.lock().unwrap()), [], "after {takes}");
        let end = Duration::from_secs(1);
        let _ = type_text("abc\nd", end, &fake);
        assert_eq!(down(&fake.strokes.lock().unwrap()), [], "after {takes}");
    }
}

#[test]
fn only_one_runs_at_a_time() {
    let (open, gate) = channel();
    let fake = Fake {
        gate: Some(Mutex::new(gate)),
        ..Fake::default()
    };
    let steps = vec![Step::Open("notepad".into())];
    let (mut keys, fake, _place) = source("turns", &config(steps), fake);
    // It takes longer than the panel waits, and is not a mistake.
    keys.act(Action::Key("a".into())).unwrap();
    let words = keys.act(Action::Key("a".into())).unwrap_err();
    assert!(words.contains("still running"));
    drop(open);
    while keys.busy.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(5));
    }
    keys.act(Action::Key("a".into())).unwrap();
    assert_eq!(fake.told.lock().unwrap().len(), 2);
}

#[test]
fn power_needs_the_right_switch() {
    use PowerAction::*;
    for (lock, power) in [(false, false), (true, false), (false, true), (true, true)] {
        let config = Config {
            lock,
            power,
            ..Config::default()
        };
        for (action, expected) in [
            (Lock, lock),
            (ScreenOff, lock),
            (Sleep, power),
            (Restart, power),
            (ShutDown, power),
        ] {
            assert_eq!(is_allowed(action, &config), expected);
        }
    }
}

#[test]
fn a_switch_counts_at_once() {
    let (mut keys, fake, place) = source("switch", &Config::default(), Fake::default());
    keys.act(Action::Power(PowerAction::Lock)).unwrap();
    assert!(keys.act(Action::Power(PowerAction::Sleep)).is_err());
    let config = Config {
        lock: false,
        ..Config::default()
    };
    // The time of a file is what tells that it has changed.
    std::thread::sleep(Duration::from_millis(30));
    config.save(&place.0).unwrap();
    assert!(keys.act(Action::Power(PowerAction::Lock)).is_err());
    assert_eq!(*fake.told.lock().unwrap(), ["Lock"]);
}
