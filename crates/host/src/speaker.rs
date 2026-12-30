//! Lets programs play to the virtual speaker while somebody listens from afar.
//!
//! ```text
//! host:           notes the usual devices -> starts a guard -> switches -> restores -> stops it
//! guard process:  waits for the host to end, in whatever way -> restores
//! ```
//!
//! A power cut ends the guard as well. So the usual devices are also noted in a file, and the next
//! start brings them back.

use crate::second::{Result, SecondError, as_administrator, wait_for_end};
use crate::shared::{Shared, lock};
use audio::speaker::{self, Usual};
use net::DeviceId;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// A viewer that lost its connection usually returns within this time. Not every game follows
/// when the device changes, so change it seldom.
const GRACE: Duration = Duration::from_secs(10);

/// Exists while the virtual speaker is the usual one because of us.
const FILE: &str = "speaker.txt";
/// After Windows starts, a headset may take this long to appear.
const LOOKS: u32 = 30;
const LOOK_INTERVAL: Duration = Duration::from_secs(2);

static NOTE: OnceLock<PathBuf> = OnceLock::new();

/// Windows has one usual device, however many sessions there are.
static STATE: Mutex<State> = Mutex::new(State {
    switched: None,
    listeners: Listeners {
        all: Vec::new(),
        uses: 0,
    },
});

struct State {
    switched: Option<Switched>,
    listeners: Listeners,
}

/// The devices that play this machine's sound.
struct Listeners {
    /// Each with whether it is a second monitor. Whoever has one sits here.
    all: Vec<(DeviceId, bool)>,
    /// Counts the arrivals, so that a waiting restoration notices a new one.
    uses: u64,
}

impl Listeners {
    fn add(&mut self, id: DeviceId, is_monitor: bool) {
        self.uses += 1;
        self.all.retain(|(other, _)| *other != id);
        self.all.push((id, is_monitor));
    }

    /// Returns whether this was the last one.
    fn remove(&mut self, id: DeviceId) -> bool {
        let before = self.all.len();
        self.all.retain(|(other, _)| *other != id);
        before > 0 && self.all.is_empty()
    }

    fn someone_sits_here(&self) -> bool {
        self.all.iter().any(|(_, is_monitor)| *is_monitor)
    }
}

struct Switched {
    original: Usual,
    guard: Child,
}

impl Drop for Switched {
    fn drop(&mut self) {
        // If this fails, the guard gets to try once this process ends.
        if speaker::restore(&self.original).is_ok() {
            let _ = self.guard.kill();
            let _ = self.guard.wait();
            forget();
        }
    }
}

fn forget() {
    if let Some(note) = NOTE.get() {
        let _ = std::fs::remove_file(note);
    }
}

/// Call it once, before anyone is served. From now on the usual devices are noted in `folder`. If
/// a power cut has left the virtual speaker as the usual one, the old one returns.
pub fn start(folder: &Path) {
    let note = NOTE.get_or_init(|| folder.join(FILE));
    let Ok(text) = std::fs::read_to_string(note) else {
        return;
    };
    std::thread::spawn(move || {
        let original = parse(&text);
        for look in 1..=LOOKS {
            // A session takes care of it from here on.
            let state = lock(&STATE);
            if state.switched.is_some() {
                return;
            }
            let _ = speaker::restore(&original);
            if look == LOOKS
                && let Ok(other) = speaker::note()
            {
                let _ = speaker::restore(&other);
            }
            if speaker::is_usual().is_ok_and(|is_usual| !is_usual) {
                return forget();
            }
            drop(state);
            std::thread::sleep(LOOK_INTERVAL);
        }
    });
}

fn parse(text: &str) -> Usual {
    let mut lines = text.lines();
    std::array::from_fn(|_| lines.next().unwrap_or_default().into())
}

/// Switches to the virtual speaker if that is right for this session.
pub(crate) fn open(shared: &Shared) {
    // A viewer on this machine would play to the virtual speaker too, and record itself.
    if shared.same_machine {
        return;
    }
    let mut state = lock(&STATE);
    let is_monitor = shared.start.second_monitor.is_some();
    state.listeners.add(shared.device, is_monitor);
    // Whoever has a second monitor wants to hear this machine's own speakers.
    if state.listeners.someone_sits_here() && speaker::has_output() {
        state.switched = None;
        // Restoring may just have happened, so look again.
        if speaker::has_output() {
            return;
        }
    }
    if state.switched.is_none() {
        state.switched = switch().ok();
    } else if speaker::switch().is_err() {
        state.switched = None;
    }
}

fn switch() -> Result<Switched> {
    if !speaker::is_installed() {
        return Err(SecondError::NoDriver);
    }
    let original = speaker::note()?;
    // First the guard, so that the device is never changed without one.
    let guard = Command::new(std::env::current_exe()?)
        .args(["speaker", "guard", &std::process::id().to_string()])
        .args(&original)
        // Whoever started us may watch our output, to see when we end.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    if let Some(note) = NOTE.get() {
        // Only for a power cut, so without it everything else still works.
        let _ = net::store::replace(
            &note.with_extension("tmp"),
            note,
            original.join("\n").as_bytes(),
        );
    }
    // From here on, dropping it undoes whatever has happened.
    let switched = Switched { original, guard };
    speaker::switch()?;
    Ok(switched)
}

/// Brings the usual device back if nobody else listens, now or soon unless a viewer returns.
pub(crate) fn release(id: DeviceId, now: bool) {
    let mut state = lock(&STATE);
    if !state.listeners.remove(id) {
        return;
    }
    if now {
        state.switched = None;
    } else if state.switched.is_some() {
        let uses = state.listeners.uses;
        std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            let mut state = lock(&STATE);
            if state.listeners.uses == uses {
                state.switched = None;
            }
        });
    }
}

/// Waits for the host process to end, in whatever way, and then brings the usual devices back.
pub fn guard(process: u32, original: Usual) -> Result<()> {
    wait_for_end(process)?;
    for _ in 0..5 {
        if speaker::restore(&original).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(speaker::restore(&original)?)
}

/// Installs the virtual speaker after Windows has asked the person at this machine.
pub fn install() -> std::result::Result<(), Box<dyn std::error::Error>> {
    if speaker::is_installed() {
        return Ok(());
    }
    if speaker::driver().is_none() {
        return Err(advice().into());
    }
    as_administrator("speaker install-now").map_err(|error| match error {
        SecondError::Refused => "Windows was not allowed to install the virtual speaker.".into(),
        SecondError::Install => {
            "The virtual speaker could not be installed; `tether speaker install-now` in an \
             administrator's terminal shows why."
                .into()
        }
        other => Box::from(other),
    })
}

/// What to do for sound on a machine that has nothing to play to.
pub fn advice() -> &'static str {
    if speaker::driver().is_some() {
        "The controlled device has no virtual speaker. Install it there, on Tether's page for \
         that device."
    } else {
        "The controlled device has no virtual speaker. Its driver comes with Steam: install Steam \
         there, then the speaker on Tether's page for that device."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_one_who_leaves_ends_it() {
        let [a, b] = ['a', 'b'].map(|d| d.to_string().repeat(64).parse().unwrap());
        let mut listeners = Listeners {
            all: Vec::new(),
            uses: 0,
        };
        assert!(!listeners.remove(a), "it had no sound");
        listeners.add(a, false);
        listeners.add(b, true);
        listeners.add(b, true);
        assert!(listeners.someone_sits_here());
        assert!(!listeners.remove(b));
        assert!(!listeners.someone_sits_here());
        assert!(!listeners.remove(b));
        assert!(listeners.remove(a));
    }

    #[test]
    fn noted_devices_are_read_back() {
        let original: Usual = ["{0.0.0}.{a}".into(), String::new(), "{0.0.0}.{b}".into()];
        assert_eq!(parse(&original.join("\n")), original);
        assert_eq!(parse("{0.0.0}.{a}\r\n"), ["{0.0.0}.{a}", "", ""]);
        assert_eq!(parse(""), ["", "", ""]);
    }
}
