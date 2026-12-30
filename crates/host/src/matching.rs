//! Gives this machine the viewer's resolution and refresh rate while the viewer controls it.
//!
//! ```text
//! guard process:  notes the layout -> "ready" -> waits for the host to end -> restores
//! host:           starts a guard -> changes the display -> restores -> stops the guard
//! ```
//!
//! The guard has the [`Turn`] all the while. So nobody can mistake a changed layout for the
//! original one, not even a host that starts right after another one has crashed.
//!
//! The second monitors of other viewers stay as they are through all of this.

use crate::Options;
use crate::screens::{Original, Screens};
use crate::second::{Result, SecondError, SecondMonitor, State, wait_for_end};
use monitor::{Mode, Name, Snapshot, Turn};
use net::{Device, Session, control};
use proto::wire::{Control, Start};
use std::io::{Error, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// The virtual display stands in for the real ones now, on this viewer's behalf.
    pub stands_in: bool,
    /// Something that the person at the viewer should know.
    pub notice: Option<String>,
}

impl Outcome {
    fn unchanged(notice: String) -> Self {
        Self {
            stands_in: false,
            notice: Some(notice),
        }
    }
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
    original: Box<dyn Original>,
    screens: Arc<dyn Screens>,
}

impl Drop for Matched {
    fn drop(&mut self) {
        let mut keep = self.screens.attached();
        keep.retain(|name| !self.is_virtual || *name != self.name);
        let _ = self.original.restore(&keep);
    }
}

impl Matched {
    fn is_in_effect(&self) -> bool {
        self.screens.current_mode(&self.name) == Some(self.mode)
            && (!self.is_virtual || self.screens.attached().contains(&self.name))
    }

    pub(crate) fn stand_in(&self) -> Option<Name> {
        self.is_virtual.then_some(self.name)
    }

    fn outcome(&self) -> Outcome {
        Outcome {
            stands_in: self.is_virtual,
            notice: self.notice.clone(),
        }
    }

    /// Changes one real display, or replaces them all by a virtual one that is not `taken`.
    fn open(
        screens: &Arc<dyn Screens>,
        wanted: Mode,
        index: u32,
        change: Option<(Name, Mode)>,
        taken: &[Name],
    ) -> Result<Self> {
        // From here on, dropping it undoes whatever has happened.
        let mut matched = Self {
            wanted,
            index,
            name: [0; 32],
            mode: wanted,
            is_virtual: change.is_none(),
            notice: None,
            original: screens.note()?,
            screens: screens.clone(),
        };
        match change {
            Some((name, mode)) => {
                screens.switch(&name, mode)?;
                (matched.name, matched.mode) = (name, mode);
            }
            None => {
                matched.name = screens.attach_alone(wanted, taken)?;
                matched.mode = screens.current_mode(&matched.name).unwrap_or(wanted);
            }
        }
        Ok(matched)
    }
}

impl SecondMonitor {
    /// Slow. Whatever goes wrong, the viewer can still see the display as it is.
    fn match_to(&self, device: &Device, index: u32, wanted: Mode) -> Outcome {
        self.0.change(|state| state.match_to(device, index, wanted))
    }
}

impl State {
    pub(crate) fn match_to(&mut self, device: &Device, index: u32, wanted: Mode) -> Outcome {
        // One display has one size, and who came first decides.
        let matched = self.matched.get().map(|m| (m.wanted, m.index));
        if let Some(other) = self.matched.other(device.id) {
            if matched == Some((wanted, index)) {
                return Outcome::default();
            }
            return Outcome::unchanged(format!(
                "The other screen keeps its size while {} is connected.",
                other.name
            ));
        }
        self.displays.clear(device.id);
        if let Some(matched) = self.matched.resume(device.id)
            && (matched.wanted, matched.index) == (wanted, index)
            && matched.is_in_effect()
        {
            return matched.outcome();
        }
        // Compare with the original layout, not with what the last viewer wanted.
        self.matched.clear();
        let (matched, notice) = self.change(index, wanted).unwrap_or_else(|error| {
            let notice = format!("The other screen kept its resolution: {error}.");
            (None, Some(notice))
        });
        let Some(mut matched) = matched else {
            return Outcome {
                stands_in: false,
                notice,
            };
        };
        matched.notice = notice;
        let outcome = matched.outcome();
        self.matched.give(matched, device);
        outcome
    }

    fn change(&mut self, index: u32, wanted: Mode) -> Result<(Option<Matched>, Option<String>)> {
        let screens = self.screens.clone();
        let name = screens.find(index)?;
        let second = self
            .displays
            .all()
            .find(|(display, ..)| display.name == name);
        if let Some((_, owner, _)) = second {
            let notice = format!(
                "This screen belongs to {}, so it stays as it is.",
                owner.name
            );
            return Ok((None, Some(notice)));
        }
        let current = screens.current_mode(&name);
        let offered = screens.modes(&name);
        let mut has_virtual = screens.is_installed();
        // Who has the virtual display that would have been better.
        let mut in_the_way = String::new();
        loop {
            let choice = choose(wanted, current, &offered, has_virtual);
            let real = |mode| Matched::open(&screens, wanted, index, Some((name, mode)), &[]);
            return Ok(match choice {
                Choice::Keep => (None, None),
                Choice::Switch(mode) => (Some(real(mode)?), None),
                Choice::Virtual => {
                    let matched = self
                        .make_room()
                        .and_then(|()| Matched::open(&screens, wanted, index, None, &self.taken()));
                    let matched = match matched {
                        Ok(matched) => matched,
                        Err(error) => {
                            if let SecondError::Taken(_) | SecondError::AllTaken(_) = error {
                                in_the_way = format!(" No virtual one can stand in: {error}.");
                            }
                            // Make the best of the real display instead.
                            has_virtual = false;
                            continue;
                        }
                    };
                    let notice = format!(
                        "The other screen cannot show {wanted}, so a virtual one stands in. The \
                         real ones stay dark until you leave."
                    );
                    (Some(matched), Some(notice))
                }
                Choice::SizeOnly(mode) => {
                    let matched = mode.map(real).transpose()?;
                    let hz = wanted.hz;
                    let notice = format!("The other screen has no {hz} Hz at this size.");
                    (matched, Some(notice + &in_the_way))
                }
                Choice::Impossible => {
                    let notice =
                        format!("The other screen cannot show {wanted}, so it stays as it is.");
                    (None, Some(notice + &in_the_way))
                }
            });
        }
    }
}

/// Changes the display if the viewer wants that, and tells it what came of it. Returns whether the
/// virtual display now stands in for the real ones on its behalf.
pub(crate) async fn open(
    session: &mut Session,
    second: &SecondMonitor,
    options: &Options,
    start: &Start,
) -> crate::Result<bool> {
    let Some((width, height)) = start.match_display else {
        return Ok(false);
    };
    let device = session.device.clone();
    // Whoever may only look must not change anything here either.
    if options.view_only {
        let second = second.clone();
        let _ = tokio::task::spawn_blocking(move || second.release(device.id, true)).await;
        let notice = "The other device lets nobody change its screen.".into();
        control::send(&mut session.control.0, &Control::Notice(notice)).await?;
        return Ok(false);
    }
    let wanted =
        Mode::new(width.into(), height.into(), start.max_fps.into()).ok_or(SecondError::Mode)?;
    control::send(&mut session.control.0, &Control::Preparing).await?;
    let (second, index) = (second.clone(), options.display);
    let outcome = tokio::task::spawn_blocking(move || second.match_to(&device, index, wanted))
        .await
        .map_err(Error::other)?;
    if let Some(notice) = outcome.notice {
        control::send(&mut session.control.0, &Control::Notice(notice)).await?;
    }
    Ok(outcome.stands_in)
}

/// The process that brings the real displays back if this one dies.
#[derive(Debug)]
pub(crate) struct LayoutGuard(Child);

impl LayoutGuard {
    /// Everything is as it was.
    pub fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts this program once more, and returns when that one has noted the layout.
pub(crate) fn start_guard() -> Result<LayoutGuard> {
    let mut process = Command::new(std::env::current_exe()?)
        .args(["display", "guard-layout", &std::process::id().to_string()])
        // Our own input may tell us when to end.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let (tell, told) = channel();
    if let Some(mut output) = process.stdout.take() {
        std::thread::spawn(move || tell.send(output.read_exact(&mut [0; 1]).is_ok()));
    }
    let mut guard = LayoutGuard(process);
    if told.recv_timeout(READY_LIMIT) == Ok(true) {
        return Ok(guard);
    }
    guard.stop();
    Err(Error::other("it did not get ready").into())
}

/// Remembers the layout, waits for the host process to end in whatever way, and then brings the
/// layout back. The host's virtual displays all go with it.
pub fn guard(process: u32) -> Result<()> {
    let Some(_turn) = Turn::take(TURN_LIMIT)? else {
        return Err(Error::other("another one is still at work").into());
    };
    let original = Snapshot::take()?;
    let mut output = std::io::stdout();
    output.write_all(b"ready\n")?;
    output.flush()?;
    wait_for_end(process)?;
    let mut result = original.restore(&[]);
    for _ in 1..ATTEMPTS {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        result = original.restore(&[]);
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
