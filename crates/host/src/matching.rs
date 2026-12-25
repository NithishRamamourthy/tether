//! Gives this machine the viewer's resolution and refresh rate while the viewer controls it.
//!
//! ```text
//! guard process:  notes the layout -> "ready" -> waits for the host to end -> restores
//! host:           starts a guard -> changes the display -> restores -> stops the guard
//! ```
//!
//! The guard holds a named mutex all the while. So nobody can mistake a changed layout for the
//! original one, not even a host that starts right after another one has crashed.

use crate::Options;
use crate::second::{Result, SecondError, SecondMonitor, wait_for_end};
use crate::shared::lock;
use media::Display;
use monitor::{Mode, Name, Snapshot};
use net::{Session, control};
use proto::wire::{Control, Start};
use std::io::{Error, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;
use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CreateMutexW, WaitForSingleObject};
use windows::core::w;

/// The guard first waits for an earlier one to finish its work.
const TURN_LIMIT: Duration = Duration::from_secs(8);
const READY_LIMIT: Duration = Duration::from_secs(10);
/// Each attempt may make the screens go dark for a moment.
const ATTEMPTS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// The display is like that already.
    Keep,
    Switch(Mode),
    /// The virtual display takes the place of the real ones.
    Virtual,
    /// Only the size fits. `None` if the display is like that already.
    SizeOnly(Option<Mode>),
    Impossible,
}

/// Displays report 59.94 Hz as 59 or as 60.
fn same_rate(a: u32, b: u32) -> bool {
    a.abs_diff(b) <= 1
}

fn choose(wanted: Mode, current: Option<Mode>, offered: &[Mode], has_virtual: bool) -> Choice {
    let fits = |mode: &Mode| (mode.width, mode.height) == (wanted.width, wanted.height);
    let current = current.filter(fits);
    if current.is_some_and(|mode| same_rate(mode.hz, wanted.hz)) {
        return Choice::Keep;
    }
    let sizes = || offered.iter().copied().filter(fits);
    let exact = sizes()
        .filter(|mode| same_rate(mode.hz, wanted.hz))
        .min_by_key(|mode| mode.hz.abs_diff(wanted.hz));
    if let Some(mode) = exact {
        return Choice::Switch(mode);
    }
    if has_virtual {
        return Choice::Virtual;
    }
    // Frames beyond the viewer's rate would be wasted, so prefer the best rate below it.
    let below = sizes()
        .filter(|m| m.hz <= wanted.hz)
        .max_by_key(|mode| mode.hz);
    match below.or_else(|| sizes().min_by_key(|mode| mode.hz)) {
        Some(mode) if current == Some(mode) => Choice::SizeOnly(None),
        Some(mode) => Choice::SizeOnly(Some(mode)),
        None => Choice::Impossible,
    }
}

/// How it went, as far as the session needs to know.
#[derive(Clone, Default)]
struct Outcome {
    /// The virtual display, if that is the one to stream now.
    display: Option<Name>,
    /// Something that the person at the viewer should know.
    notice: Option<String>,
}

/// A changed layout. Dropping it brings the original one back.
#[derive(Debug)]
pub struct Matched {
    wanted: Mode,
    index: u32,
    /// The display that was changed or added, and the mode that it got.
    name: Name,
    mode: Mode,
    is_virtual: bool,
    notice: Option<String>,
    original: Snapshot,
    guard: Child,
}

impl Drop for Matched {
    fn drop(&mut self) {
        // If this fails, the guard gets to try once this process ends.
        if self.original.restore().is_ok() {
            stop(&mut self.guard);
        }
    }
}

fn stop(guard: &mut Child) {
    let _ = guard.kill();
    let _ = guard.wait();
}

impl Matched {
    fn is_in_effect(&self) -> bool {
        monitor::current_mode(&self.name) == Some(self.mode)
            && (!self.is_virtual || monitor::is_attached())
    }

    fn outcome(&self) -> Outcome {
        Outcome {
            display: self.is_virtual.then_some(self.name),
            notice: self.notice.clone(),
        }
    }

    /// Changes one real display, or replaces them all by the virtual one without a `name`.
    fn open(wanted: Mode, index: u32, change: Option<(Name, Mode)>) -> Result<Self> {
        // First the guard, so that the layout is never changed without one.
        let mut guard = start_guard()?;
        let original = match Snapshot::take() {
            Ok(original) => original,
            Err(error) => {
                stop(&mut guard);
                return Err(error.into());
            }
        };
        // From here on, dropping it undoes whatever has happened.
        let mut matched = Self {
            wanted,
            index,
            name: [0; 32],
            mode: wanted,
            is_virtual: change.is_none(),
            notice: None,
            original,
            guard,
        };
        match change {
            Some((name, mode)) => {
                monitor::switch(&name, mode)?;
                (matched.name, matched.mode) = (name, mode);
            }
            None => matched.name = monitor::attach_alone(wanted)?,
        }
        Ok(matched)
    }
}

impl SecondMonitor {
    /// Slow. Whatever goes wrong, the viewer can still see the display as it is.
    fn match_to(&self, index: u32, wanted: Mode) -> Outcome {
        let mut state = lock(&self.0);
        state.uses += 1;
        state.display = None;
        if let Some(matched) = &state.matched
            && (matched.wanted, matched.index) == (wanted, index)
            && matched.is_in_effect()
        {
            return matched.outcome();
        }
        // Compare with the original layout, not with what the last viewer wanted.
        state.matched = None;
        let (matched, notice) = change(index, wanted).unwrap_or_else(|error| {
            let notice = format!("The other screen kept its resolution: {error}.");
            (None, Some(notice))
        });
        let Some(mut matched) = matched else {
            return Outcome {
                display: None,
                notice,
            };
        };
        matched.notice = notice;
        let outcome = matched.outcome();
        state.matched = Some(matched);
        outcome
    }
}

fn change(index: u32, wanted: Mode) -> Result<(Option<Matched>, Option<String>)> {
    let name = Display::find(index)?.name();
    let current = monitor::current_mode(&name);
    let offered = monitor::modes(&name);
    let mut has_virtual = monitor::is_installed();
    loop {
        return Ok(match choose(wanted, current, &offered, has_virtual) {
            Choice::Keep => (None, None),
            Choice::Switch(mode) => (
                Some(Matched::open(wanted, index, Some((name, mode)))?),
                None,
            ),
            Choice::Virtual => {
                let Ok(matched) = Matched::open(wanted, index, None) else {
                    // Make the best of the real display instead.
                    has_virtual = false;
                    continue;
                };
                let notice = format!(
                    "The other screen cannot show {wanted}, so a virtual one stands in. The real \
                     ones stay dark until you leave."
                );
                (Some(matched), Some(notice))
            }
            Choice::SizeOnly(mode) => {
                let matched = mode
                    .map(|mode| Matched::open(wanted, index, Some((name, mode))))
                    .transpose()?;
                let notice = format!("The other screen has no {} Hz at this size.", wanted.hz);
                (matched, Some(notice))
            }
            Choice::Impossible => {
                let notice =
                    format!("The other screen cannot show {wanted}, so it stays as it is.");
                (None, Some(notice))
            }
        });
    }
}

/// Changes the display if the viewer wants that, and tells it what came of it. Returns the
/// virtual display, if that is the one to stream now.
pub(crate) async fn open(
    session: &mut Session,
    second: &SecondMonitor,
    options: &Options,
    start: &Start,
) -> crate::Result<Option<Display>> {
    let Some((width, height)) = start.match_display else {
        return Ok(None);
    };
    // Whoever may only look must not change anything here either.
    if options.view_only {
        let second = second.clone();
        let _ = tokio::task::spawn_blocking(move || second.release(true)).await;
        let notice = "The other device lets nobody change its screen.".into();
        control::send(&mut session.control.0, &Control::Notice(notice)).await?;
        return Ok(None);
    }
    let wanted =
        Mode::new(width.into(), height.into(), start.max_fps.into()).ok_or(SecondError::Mode)?;
    control::send(&mut session.control.0, &Control::Preparing).await?;
    let (second, index) = (second.clone(), options.display);
    let outcome = tokio::task::spawn_blocking(move || second.match_to(index, wanted))
        .await
        .map_err(Error::other)?;
    if let Some(notice) = outcome.notice {
        control::send(&mut session.control.0, &Control::Notice(notice)).await?;
    }
    Ok(outcome.display.map(Display::named))
}

/// Starts this program once more, and returns when that one has noted the layout.
fn start_guard() -> Result<Child> {
    let mut guard = Command::new(std::env::current_exe()?)
        .args(["display", "guard-layout", &std::process::id().to_string()])
        // Our own input may tell us when to end.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let (tell, told) = channel();
    if let Some(mut output) = guard.stdout.take() {
        std::thread::spawn(move || tell.send(output.read_exact(&mut [0; 1]).is_ok()));
    }
    if told.recv_timeout(READY_LIMIT) == Ok(true) {
        return Ok(guard);
    }
    stop(&mut guard);
    Err(Error::other("it did not get ready").into())
}

/// Remembers the layout, waits for the host process to end in whatever way, and then brings the
/// layout back.
pub fn guard(process: u32) -> Result<()> {
    // SAFETY: a static name. The handle stays open until this process ends, and with it the
    // mutex is free for the next guard.
    let turn = unsafe {
        let turn = CreateMutexW(None, false, w!("Local\\TetherDisplayLayout"))?;
        WaitForSingleObject(turn, TURN_LIMIT.as_millis() as u32)
    };
    if turn != WAIT_OBJECT_0 && turn != WAIT_ABANDONED {
        return Err(Error::other("another one is still at work").into());
    }
    let original = Snapshot::take()?;
    let mut output = std::io::stdout();
    output.write_all(b"ready\n")?;
    output.flush()?;
    wait_for_end(process)?;
    let mut result = original.restore();
    for _ in 1..ATTEMPTS {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        result = original.restore();
    }
    Ok(result?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode::new(width, height, hz).unwrap()
    }

    #[test]
    fn a_display_that_fits_is_left_alone() {
        let offered = [mode(2560, 1440, 60), mode(2560, 1440, 144)];
        for (current, wanted) in [(144, 144), (59, 60), (60, 59)] {
            let choice = choose(
                mode(2560, 1440, wanted),
                Some(mode(2560, 1440, current)),
                &offered,
                true,
            );
            assert_eq!(choice, Choice::Keep);
        }
    }

    #[test]
    fn the_real_display_comes_before_the_virtual_one() {
        let offered = [
            mode(2560, 1440, 280),
            mode(1920, 1080, 59),
            mode(1920, 1080, 60),
        ];
        let current = Some(offered[0]);
        for has_virtual in [true, false] {
            let choice = choose(mode(1920, 1080, 60), current, &offered, has_virtual);
            assert_eq!(choice, Choice::Switch(offered[2]));
        }
        let wanted = mode(2880, 1800, 90);
        assert_eq!(choose(wanted, current, &offered, true), Choice::Virtual);
        assert_eq!(choose(wanted, current, &offered, false), Choice::Impossible);
        assert_eq!(choose(wanted, None, &[], false), Choice::Impossible);
    }

    #[test]
    fn without_the_rate_the_size_still_counts() {
        let offered = [
            mode(2560, 1440, 60),
            mode(2560, 1440, 120),
            mode(2560, 1440, 165),
        ];
        let current = Some(mode(1920, 1080, 60));
        let best = |hz, current| choose(mode(2560, 1440, hz), current, &offered, false);
        assert_eq!(best(144, current), Choice::SizeOnly(Some(offered[1])));
        assert_eq!(best(30, current), Choice::SizeOnly(Some(offered[0])));
        assert_eq!(best(280, Some(offered[2])), Choice::SizeOnly(None));
        assert_eq!(
            choose(mode(2560, 1440, 280), current, &offered, true),
            Choice::Virtual
        );
    }
}
