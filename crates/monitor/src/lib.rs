//! Extra displays that exist only in software, for viewers that serve as more monitors.
//!
//! They come from Virtual Display Driver. Once that is installed, its displays are always plugged
//! in as far as Windows can tell. So the layout without them is the one that gets saved, and one
//! with them is only applied for now. After a restart they are therefore gone. Which of them is
//! free is always read from Windows' layout and never remembered, so it is right after a crash.

mod driver;
mod folder;
mod layout;
mod modes;
mod plan;
mod removal;
mod settings;
mod switch;
mod turn;
mod user;

pub use driver::{install, prepare, uninstall};
pub use layout::{attached, count, current_mode, is_attached, is_installed, names};
pub use modes::nearest;
pub use removal::Removal;
pub use switch::{Snapshot, attach_alone, modes, switch};
pub use turn::Turn;

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

pub type Result<T> = std::result::Result<T, MonitorError>;

#[derive(Debug, thiserror::Error)]
pub enum MonitorError {
    #[error("the virtual display driver is not installed")]
    NotInstalled,
    #[error("{0} is missing or not the expected version")]
    BadFile(String),
    #[error("the driver's settings in {0} cannot be used")]
    Settings(String),
    #[error("Windows did not start the virtual display driver")]
    NotStarted,
    #[error("Windows refused the display layout (error {0})")]
    Layout(i32),
    #[error("the virtual display does not offer {0}")]
    NoSuchMode(Mode),
    #[error("Windows refused {0}")]
    Refused(Mode),
    #[error("somebody has to sign in first")]
    NobodySignedIn,
    #[error("it is the only display in use")]
    OnlyDisplay,
    #[error("all virtual displays are in use")]
    NoneFree,
    #[error("a virtual display is in use; remove it first")]
    InUse,
    #[error("Windows has to restart before the driver can")]
    RestartWindows,
    #[error(transparent)]
    Windows(#[from] windows::core::Error),
    #[error("{0}: {1}")]
    File(String, std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

impl Mode {
    /// Refuses what no display has. The numbers come from the other machine.
    pub fn new(width: u32, height: u32, hz: u32) -> Option<Self> {
        ((640..=7680).contains(&width)
            && (480..=4320).contains(&height)
            && (24..=500).contains(&hz))
        .then_some(Self { width, height, hz })
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}x{} at {} Hz", self.width, self.height, self.hz)
    }
}

/// Where the driver's files are: beside the program.
pub fn driver_folder() -> std::path::PathBuf {
    let program = std::env::current_exe().unwrap_or_default();
    program.with_file_name("driver")
}

/// How Windows calls a display, NUL-terminated.
pub type Name = [u16; 32];

/// Extends the desktop onto a free virtual display, to the right of the others. It belongs to the
/// caller. If the driver does not have the mode, it gets the nearest one: [`current_mode`] tells.
pub fn attach(mode: Mode) -> Result<Name> {
    attach_beside(mode, &[], |_| Ok::<_, MonitorError>(()))
}

/// The same, but none of those in `taken`: Windows may have dropped one whose owner wants it back.
/// `before` hears which display it will be, before anything has changed.
pub fn attach_beside<E: From<MonitorError>>(
    mode: Mode,
    taken: &[Name],
    before: impl FnOnce(&Name) -> std::result::Result<(), E>,
) -> std::result::Result<Name, E> {
    if !is_installed() {
        return Err(MonitorError::NotInstalled.into());
    }
    let mode = modes::choose(mode, &teach(mode, taken)?)?;
    let name = layout::free(taken)?;
    before(&name)?;
    if let Err(error) = layout::attach(&name, mode) {
        let _ = layout::detach(&[name]);
        return Err(error.into());
    }
    Ok(name)
}

/// Adds the same display again after Windows dropped it.
pub fn attach_again(name: &Name, mode: Mode) -> Result<()> {
    layout::attach(name, mode)
}

/// Sees to it that the driver offers `mode`, now if possible and otherwise after its next start.
/// Returns what it offers now. `taken` as in [`attach_beside`].
pub fn teach(mode: Mode, taken: &[Name]) -> Result<Vec<Mode>> {
    /// Asking the driver again would only take time.
    static TRIED: Mutex<Vec<Mode>> = Mutex::new(Vec::new());
    let offered = switch::modes(&layout::free(taken)?);
    if offered.contains(&mode) {
        return Ok(offered);
    }
    // Normal users can change that folder, so nothing with more rights may write there.
    if let Err(error) = user::as_user(|| settings::add(mode)) {
        return if offered.is_empty() {
            Err(error)
        } else {
            Ok(offered)
        };
    }
    // Reading the settings again unplugs all displays, so nobody may use one. Windows may also
    // return to its saved layout then, which would undo what another viewer has changed.
    let mut tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
    if is_attached() || !taken.is_empty() || turn::is_taken() || tried.contains(&mode) {
        return Ok(offered);
    }
    tried.push(mode);
    let before = count();
    if driver::reload().is_err() {
        return Ok(offered);
    }
    // Each display is unplugged and plugged in again. Windows may then extend onto it.
    std::thread::sleep(Duration::from_secs(1));
    layout::wait_until(Duration::from_secs(10), || count() >= before)?;
    std::thread::sleep(Duration::from_secs(1));
    detach_all()?;
    let name = layout::free(taken)?;
    let _ = layout::wait_until(Duration::from_secs(2), || {
        switch::modes(&name).contains(&mode)
    });
    Ok(switch::modes(&name))
}

/// Takes one display away because a person wants that. This also ends its session, wherever that
/// runs. Returns whether it was there.
pub fn remove_one(name: &Name) -> Result<bool> {
    removal::announce(name);
    detach(name)
}

/// The same for all of them.
pub fn remove() -> Result<bool> {
    // Windows may have dropped one just now, and its session would bring it back.
    names().iter().for_each(removal::announce);
    detach_all()
}

/// Takes just this virtual display off the desktop again. Its windows move to the other displays.
/// Returns whether it was there.
pub fn detach(name: &Name) -> Result<bool> {
    layout::detach(&[*name])
}

pub fn detach_all() -> Result<bool> {
    layout::detach(&names())
}

/// Whether this machine can give several viewers a display each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Several {
    NoDriver,
    /// It is set up for one, by an older version or another program. [`prepare`] changes that.
    No,
    /// It is set up for several, but the driver still has one. Restarting Windows may help.
    Pending,
    Yes(usize),
}

pub fn several() -> Several {
    if is_installed() {
        judge(count(), settings::displays())
    } else {
        Several::NoDriver
    }
}

fn judge(count: usize, wanted: Option<u32>) -> Several {
    match (count, wanted) {
        (2.., _) => Several::Yes(count),
        (_, Some(2..)) => Several::Pending,
        _ => Several::No,
    }
}

/// How people call a display: `DISPLAY5`.
pub fn short_name(name: &Name) -> String {
    layout::text(name).trim_start_matches(r"\\.\").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_driver_shows_counts_more_than_its_settings() {
        assert_eq!(judge(4, Some(4)), Several::Yes(4));
        assert_eq!(judge(2, None), Several::Yes(2));
        assert_eq!(judge(1, Some(4)), Several::Pending);
        assert_eq!(judge(1, Some(1)), Several::No);
        assert_eq!(judge(1, None), Several::No);
    }
}
