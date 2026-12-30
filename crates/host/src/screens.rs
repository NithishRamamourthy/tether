//! What viewers change about this machine's displays goes through [`Screens`], so that tests can
//! pretend. [`Windows`] is the real one, with the guard processes that undo everything if this
//! process dies.

use crate::matching::{LayoutGuard, start_guard};
use crate::second::{Result, install, wait_for_end};
use crate::shared::lock;
use media::Display;
use monitor::{Mode, MonitorError, Name, Removal, Snapshot, Turn};
use std::fmt::Debug;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::Duration;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// Whether a person here removed a display.
pub(crate) trait Wish: Debug + Send {
    fn is_wanted(&self) -> bool;
}

/// The real displays as they were. A guard brings them back if this process dies.
pub(crate) trait Original: Debug + Send {
    /// Brings them back, and keeps of the virtual ones only those in `keep`.
    fn restore(&mut self, keep: &[Name]) -> Result<()>;
}

pub(crate) trait Screens: Debug + Send + Sync {
    fn is_installed(&self) -> bool;
    fn install(&self, mode: Mode) -> Result<()>;
    /// How many virtual displays the driver has.
    fn count(&self) -> usize;
    /// Which of them are part of the desktop, as Windows sees it.
    fn attached(&self) -> Vec<Name>;
    /// Adds one that is not `taken`, guarded from before it is there.
    fn attach(&self, mode: Mode, taken: &[Name]) -> Result<(Name, Box<dyn Wish>)>;
    fn attach_again(&self, name: &Name, mode: Mode) -> Result<()>;
    /// Removes it, and then needs no guard for it.
    fn detach(&self, name: &Name) -> Result<()>;
    /// The `index`th display of the desktop.
    fn find(&self, index: u32) -> Result<Name>;
    fn current_mode(&self, name: &Name) -> Option<Mode>;
    fn modes(&self, name: &Name) -> Vec<Mode>;
    /// Notes the real displays, before one of the two changes below.
    fn note(&self) -> Result<Box<dyn Original>>;
    fn switch(&self, name: &Name, mode: Mode) -> Result<()>;
    /// Adds a virtual display in the place of all real ones.
    fn attach_alone(&self, mode: Mode, taken: &[Name]) -> Result<Name>;
}

#[derive(Debug, Default)]
pub(crate) struct Windows {
    guard: Mutex<Option<Guard>>,
}

impl Wish for Removal {
    fn is_wanted(&self) -> bool {
        Removal::is_wanted(self)
    }
}

#[derive(Debug)]
struct Noted {
    layout: Snapshot,
    guard: LayoutGuard,
}

impl Original for Noted {
    fn restore(&mut self, keep: &[Name]) -> Result<()> {
        // If this fails, the guard gets to try once this process ends.
        self.layout.restore(keep)?;
        self.guard.stop();
        Ok(())
    }
}

impl Screens for Windows {
    fn is_installed(&self) -> bool {
        monitor::is_installed()
    }

    fn install(&self, mode: Mode) -> Result<()> {
        install(mode)
    }

    fn count(&self) -> usize {
        monitor::count()
    }

    fn attached(&self) -> Vec<Name> {
        monitor::attached()
    }

    fn attach(&self, mode: Mode, taken: &[Name]) -> Result<(Name, Box<dyn Wish>)> {
        let mut chosen = None;
        let result = monitor::attach_beside(mode, taken, |name| {
            // Forgets earlier removals, but none from now on.
            let removal = Removal::watch(name)?;
            // The display must never be there without a guard.
            Guard::add(&mut lock(&self.guard), name)?;
            chosen = Some((*name, removal));
            Ok(())
        });
        match (result, chosen) {
            (Ok(name), Some((_, removal))) => Ok((name, Box::new(removal))),
            (Ok(_), None) => Err(MonitorError::NotStarted.into()),
            (Err(error), chosen) => {
                if let Some((name, _)) = chosen
                    && !monitor::attached().contains(&name)
                {
                    Guard::remove(&mut lock(&self.guard), &name);
                }
                Err(error)
            }
        }
    }

    fn attach_again(&self, name: &Name, mode: Mode) -> Result<()> {
        Ok(monitor::attach_again(name, mode)?)
    }

    fn detach(&self, name: &Name) -> Result<()> {
        // If this fails, the guard gets to try once this process ends.
        monitor::detach(name)?;
        Guard::remove(&mut lock(&self.guard), name);
        Ok(())
    }

    fn find(&self, index: u32) -> Result<Name> {
        Ok(Display::find(index)?.name())
    }

    fn current_mode(&self, name: &Name) -> Option<Mode> {
        monitor::current_mode(name)
    }

    fn modes(&self, name: &Name) -> Vec<Mode> {
        monitor::modes(name)
    }

    fn note(&self) -> Result<Box<dyn Original>> {
        let mut guard = start_guard()?;
        match Snapshot::take() {
            Ok(layout) => Ok(Box::new(Noted { layout, guard })),
            Err(error) => {
                guard.stop();
                Err(error.into())
            }
        }
    }

    fn switch(&self, name: &Name, mode: Mode) -> Result<()> {
        Ok(monitor::switch(name, mode)?)
    }

    fn attach_alone(&self, mode: Mode, taken: &[Name]) -> Result<Name> {
        Ok(monitor::attach_alone(mode, taken)?)
    }
}

/// One process that removes all virtual displays of this one if it dies. It hears their names on
/// its input, which also ends when this process does.
#[derive(Debug)]
struct Guard {
    process: Child,
    input: ChildStdin,
    names: Vec<Name>,
}

impl Guard {
    fn start() -> Result<Self> {
        let mut process = Command::new(std::env::current_exe()?)
            .args(["display", "guard", &std::process::id().to_string()])
            .stdin(Stdio::piped())
            // Whoever started us may watch our output, to see when we end.
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()?;
        let input = process.stdin.take().ok_or(std::io::ErrorKind::BrokenPipe);
        Ok(Self {
            process,
            input: input.map_err(std::io::Error::from)?,
            names: Vec::new(),
        })
    }

    fn tell(&mut self, sign: char, name: &Name) -> std::io::Result<()> {
        writeln!(self.input, "{sign}{}", monitor::short_name(name))
    }

    fn add(guard: &mut Option<Self>, name: &Name) -> Result<()> {
        // Somebody may have ended it.
        let is_alive = |guard: &mut Self| matches!(guard.process.try_wait(), Ok(None));
        if !guard.as_mut().is_some_and(is_alive) {
            let names = guard.take().map(|old| old.names).unwrap_or_default();
            let new = guard.insert(Self::start()?);
            for name in names {
                new.tell('+', &name)?;
                new.names.push(name);
            }
        }
        if let Some(guard) = guard
            && !guard.names.contains(name)
        {
            guard.tell('+', name)?;
            guard.names.push(*name);
        }
        Ok(())
    }

    fn remove(slot: &mut Option<Self>, name: &Name) {
        let Some(guard) = slot else { return };
        guard.names.retain(|n| n != name);
        if guard.names.is_empty() {
            let _ = guard.process.kill();
            let _ = guard.process.wait();
            *slot = None;
        } else {
            let _ = guard.tell('-', name);
        }
    }
}

/// Which displays are left, from what the guard has heard.
fn left(lines: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in lines {
        if let Some(name) = line.strip_prefix('+') {
            names.push(name.into());
        } else if let Some(name) = line.strip_prefix('-') {
            names.retain(|n| n != name);
        }
    }
    names
}

/// The guard before this one, and the one of the real displays, finish first.
const TURN_LIMIT: Duration = Duration::from_secs(10);
const ATTEMPTS: u32 = 10;

/// Waits for the host process to end, in whatever way, and then removes its virtual displays.
pub(crate) fn guard(process: u32) -> Result<()> {
    let (tell, told) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(std::io::stdin()).lines() {
            let Ok(line) = line else { return };
            if tell.send(line).is_err() {
                return;
            }
        }
    });
    wait_for_end(process)?;
    // What the host has written is still there, and comes at once.
    let lines = std::iter::from_fn(|| told.recv_timeout(Duration::from_secs(2)).ok());
    let left = left(lines);
    // The real displays come back first. Only then may their layout be saved. If it takes too
    // long, `detach` notices and saves nothing.
    let _turn = Turn::take(TURN_LIMIT);
    let remove = || {
        for name in monitor::attached() {
            if left.contains(&monitor::short_name(&name)) {
                monitor::detach(&name)?;
            }
        }
        Ok(())
    };
    let mut result: Result<()> = remove();
    for _ in 1..ATTEMPTS {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
        result = remove();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guard_knows_what_is_left() {
        let lines = [
            "+DISPLAY5",
            "+DISPLAY6",
            "-DISPLAY5",
            "",
            "+DISPLAY7",
            "-DISPLAY9",
        ];
        assert_eq!(left(lines.map(String::from)), ["DISPLAY6", "DISPLAY7"]);
        let again = ["+DISPLAY5", "-DISPLAY5", "+DISPLAY5"];
        assert_eq!(left(again.map(String::from)), ["DISPLAY5"]);
        assert!(left([]).is_empty());
    }
}
