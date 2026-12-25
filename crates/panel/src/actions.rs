//! The user's shortcuts, and what turns this PC off. The phone names a shortcut and nothing more;
//! what it does stands in the PC's own configuration.

mod desktop;
mod keys;
mod target;

pub(crate) use desktop::open;
pub(crate) use target::Target;

use crate::config::{Config, Current, ICONS, Step};
use crate::message::{Action, PowerAction};
use crate::source::Source;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

const MAX_STEPS: usize = 32;
const MAX_TIME: Duration = Duration::from_secs(30);
const MAX_TEXT: usize = 4000;
/// How long to wait for a mistake that shows at once, such as a program that is not there.
const FIRST_LOOK: Duration = Duration::from_millis(700);
/// Programs lose letters that come all at once.
const LETTERS: usize = 16;
const BETWEEN_LETTERS: Duration = Duration::from_millis(5);

/// One press or release.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stroke {
    /// A virtual key, and whether it goes down.
    Key(u16, bool),
    /// A UTF-16 unit, typed whatever the keyboard layout is.
    Letter(u16, bool),
}

/// What reaches out to Windows. The tests have one that only writes down what it was told.
pub(crate) trait Performer: Send + Sync {
    fn open(&self, target: &Target) -> Result<(), String>;
    /// Returns how many of the strokes Windows has taken, from the first on.
    fn send(&self, strokes: &[Stroke]) -> usize;
    fn wait(&self, time: Duration);
    /// Since any fixed moment.
    fn now(&self) -> Duration;
    fn power(&self, action: PowerAction) -> Result<(), String>;
}

/// Whether the words name keys, such as `Ctrl+Shift+S`.
pub fn parse_keys(words: &str) -> bool {
    keys::parse(words).is_some()
}

fn is_allowed(action: PowerAction, config: &Config) -> bool {
    match action {
        PowerAction::Lock | PowerAction::ScreenOff => config.lock,
        PowerAction::Sleep | PowerAction::Restart | PowerAction::ShutDown => config.power,
    }
}

/// The right to run a shortcut. Two at once would mix up their keys.
struct Turn(Arc<AtomicBool>);

impl Turn {
    fn take(busy: &Arc<AtomicBool>) -> Option<Self> {
        let free = !busy.swap(true, Ordering::AcqRel);
        free.then(|| Self(busy.clone()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// For the whole process: a shortcut may still run when the phone leaves the page and comes back.
static BUSY: LazyLock<Arc<AtomicBool>> = LazyLock::new(Arc::default);

pub(crate) struct Keys {
    config: Arc<Current>,
    performer: Arc<dyn Performer>,
    busy: Arc<AtomicBool>,
}

impl Keys {
    pub fn new(config: Arc<Current>) -> Self {
        Self {
            config,
            performer: Arc::new(desktop::Desktop),
            busy: BUSY.clone(),
        }
    }

    fn press(&self, id: &str) -> Result<(), String> {
        let config = self.config.get();
        let shortcut = config.shortcuts.iter().find(|s| s.id == id);
        let shortcut = shortcut.ok_or("This shortcut is no longer on the PC")?;
        let steps = prepare(&shortcut.steps)?;
        let turn = Turn::take(&self.busy).ok_or("Another shortcut is still running")?;
        let performer = self.performer.clone();
        let (done, result) = channel();
        std::thread::Builder::new()
            .name("shortcut".into())
            .spawn(move || {
                let result = run(&steps, &*performer);
                drop(turn);
                let _ = done.send(result);
            })
            .map_err(|_| "The PC could not start this")?;
        match result.recv_timeout(FIRST_LOOK) {
            Ok(result) => result,
            // It goes on by itself, and the panel must not wait for it.
            Err(RecvTimeoutError::Timeout) => Ok(()),
            Err(RecvTimeoutError::Disconnected) => Err("The shortcut has failed".into()),
        }
    }
}

impl Source for Keys {
    fn read(&mut self) -> Value {
        let config = self.config.get();
        let keys = config.shortcuts.iter().map(|shortcut| {
            let icon = shortcut.icon.as_str();
            let icon = if ICONS.contains(&icon) {
                icon
            } else {
                ICONS[0]
            };
            json!({ "id": shortcut.id, "name": shortcut.name, "icon": icon })
        });
        json!({
            "keys": keys.collect::<Vec<_>>(),
            "lock": config.lock,
            "power": config.power,
        })
    }

    fn act(&mut self, action: Action) -> Result<(), String> {
        match action {
            Action::Key(id) => self.press(&id),
            Action::Power(action) if is_allowed(action, &self.config.get()) => {
                self.performer.power(action)
            }
            Action::Power(_) => Err("The PC does not allow this".into()),
            _ => Err("This cannot be done here".into()),
        }
    }
}

/// A step that has been checked.
#[derive(Debug, PartialEq)]
enum Ready {
    Open(Target),
    Keys(Vec<u16>),
    Text(String),
    Wait(Duration),
}

/// Checks all steps before the first one runs, so that no shortcut stops halfway for a reason that
/// was there from the start.
fn prepare(steps: &[Step]) -> Result<Vec<Ready>, String> {
    if steps.is_empty() {
        return Err("This shortcut has no steps".into());
    }
    if steps.len() > MAX_STEPS {
        return Err(format!("A shortcut can have {MAX_STEPS} steps at most"));
    }
    let mut waits = Duration::ZERO;
    let mut ready = Vec::with_capacity(steps.len());
    for (number, step) in (1..).zip(steps) {
        let wrong = |what: &str| format!("Step {number} of this shortcut {what}");
        ready.push(match step {
            Step::Open(words) => Ready::Open(
                Target::parse(words).ok_or_else(|| wrong("names nothing that can be opened"))?,
            ),
            Step::Keys(words) => {
                Ready::Keys(keys::parse(words).ok_or_else(|| wrong("has unknown keys"))?)
            }
            Step::Text(text) if text.len() > MAX_TEXT => return Err(wrong("has too much text")),
            Step::Text(text) => Ready::Text(text.clone()),
            Step::Wait(milliseconds) => {
                let time = Duration::from_millis((*milliseconds).into());
                waits += time;
                Ready::Wait(time)
            }
        });
    }
    if waits > MAX_TIME {
        return Err(too_long());
    }
    Ok(ready)
}

fn too_long() -> String {
    format!("A shortcut can take {} s at most", MAX_TIME.as_secs())
}

fn run(steps: &[Ready], performer: &dyn Performer) -> Result<(), String> {
    let end = performer.now() + MAX_TIME;
    for (number, step) in (1..).zip(steps) {
        if performer.now() > end {
            return Err(too_long());
        }
        let result = match step {
            Ready::Open(target) => performer.open(target),
            Ready::Keys(keys) => press(keys, performer),
            Ready::Text(text) => type_text(text, end, performer),
            Ready::Wait(time) => {
                performer.wait((*time).min(end.saturating_sub(performer.now())));
                Ok(())
            }
        };
        result.map_err(|words| format!("Step {number}: {words}"))?;
    }
    Ok(())
}

/// Keys that are down. Whatever happens, they come up again.
struct Held<'a> {
    keys: Vec<Stroke>,
    performer: &'a dyn Performer,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // One by one, so that one which Windows refuses does not keep the others down.
        while let Some(up) = self.keys.pop() {
            self.performer.send(&[up]);
        }
    }
}

/// Sends all strokes at once, so that nothing the user types comes in between, and releases what
/// is still down if Windows did not take them all.
fn send(strokes: &[Stroke], performer: &dyn Performer) -> Result<(), String> {
    let mut held = Held {
        keys: Vec::new(),
        performer,
    };
    let taken = performer.send(strokes).min(strokes.len());
    for stroke in &strokes[..taken] {
        let (up, down) = match *stroke {
            Stroke::Key(key, down) => (Stroke::Key(key, false), down),
            Stroke::Letter(letter, down) => (Stroke::Letter(letter, false), down),
        };
        if down {
            held.keys.push(up);
        } else {
            held.keys.retain(|key| *key != up);
        }
    }
    if taken < strokes.len() {
        return Err("Windows did not accept the keys".into());
    }
    Ok(())
}

fn press(keys: &[u16], performer: &dyn Performer) -> Result<(), String> {
    let down = keys.iter().map(|&key| Stroke::Key(key, true));
    let up = keys.iter().rev().map(|&key| Stroke::Key(key, false));
    send(&down.chain(up).collect::<Vec<_>>(), performer)
}

fn type_text(text: &str, end: Duration, performer: &dyn Performer) -> Result<(), String> {
    let mut strokes = Vec::new();
    for letter in text.chars() {
        let mut units = [0; 2];
        match letter {
            // Programs expect the keys for these, not the characters.
            '\n' => strokes.extend(tap(keys::ENTER)),
            '\t' => strokes.extend(tap(keys::TAB)),
            letter if letter.is_control() => {}
            letter => {
                for unit in letter.encode_utf16(&mut units) {
                    strokes.extend([Stroke::Letter(*unit, true), Stroke::Letter(*unit, false)]);
                }
            }
        }
    }
    let mut pieces = strokes.chunks(2 * LETTERS).peekable();
    while let Some(piece) = pieces.next() {
        if performer.now() > end {
            return Err(too_long());
        }
        send(piece, performer)?;
        if pieces.peek().is_some() {
            performer.wait(BETWEEN_LETTERS);
        }
    }
    Ok(())
}

fn tap(key: u16) -> [Stroke; 2] {
    [Stroke::Key(key, true), Stroke::Key(key, false)]
}

#[cfg(test)]
mod tests;
