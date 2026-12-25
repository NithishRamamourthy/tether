//! An extra display that exists only in software, for a viewer that serves as another monitor.
//!
//! The display comes from Virtual Display Driver. Once that is installed, its display is always
//! plugged in as far as Windows can tell. So the layout without it is the one that gets saved,
//! and the layout with it is only applied for now. After a restart it is therefore gone.

mod driver;
mod layout;
mod removal;
mod settings;
mod switch;
mod user;

pub use driver::{install, uninstall};
pub use layout::{current_mode, is_attached, is_installed};
pub use removal::Removal;
pub use switch::{Snapshot, attach_alone, modes, switch};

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

/// Extends the desktop onto the virtual display, to the right of the others.
pub fn attach(mode: Mode) -> Result<Name> {
    if !is_installed() {
        return Err(MonitorError::NotInstalled);
    }
    detach()?;
    // Normal users can change that folder, so nothing with more rights may write there.
    if user::as_user(|| settings::add(mode))? {
        driver::reload()?;
        // The display is unplugged and plugged in again. Windows may then extend onto it.
        layout::wait_until(Duration::from_secs(10), is_installed)?;
        std::thread::sleep(Duration::from_secs(1));
        detach()?;
    }
    let result = layout::attach(mode);
    if result.is_err() {
        let _ = detach();
    }
    result
}

/// Adds the display again after Windows dropped it. The driver knows the mode already.
pub fn attach_again(mode: Mode) -> Result<Name> {
    if !is_installed() {
        return Err(MonitorError::NotInstalled);
    }
    layout::attach(mode)
}

/// Takes the display away because a person wants that. This also ends its session, wherever that
/// runs.
pub fn remove() -> Result<bool> {
    removal::announce();
    detach()
}

/// Takes the virtual display off the desktop again. Its windows move to the other displays.
/// Returns whether there was one.
pub fn detach() -> Result<bool> {
    layout::detach()
}
