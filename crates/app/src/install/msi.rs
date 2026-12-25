//! What Windows Installer cannot do itself, for the package that `scripts/msi.py` builds.
//!
//! The package copies the files, makes the shortcut and stops the service. It starts these
//! commands with the rights of the system, where nobody sees a window, so none of them may ask
//! or show anything.

use super::{firewall, need_administrator, registry, remove_service};
use crate::service::{self, State};
use crate::{Arguments, Result};
use std::time::Duration;
use windows::Win32::System::ApplicationInstallationAndServicing::MsiEnumRelatedProductsW;
use windows::Win32::System::EventLog::{
    DeregisterEventSource, EVENTLOG_ERROR_TYPE, RegisterEventSourceW, ReportEventW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// The same for all versions, and in `scripts/msi.py`.
const FAMILY: PCWSTR = w!("{7E0C1B52-3C0B-4B7E-9C55-5D0B8E1F6A42}");

const SPEAKER_LIMIT: Duration = Duration::from_secs(60);

/// Whether the installed copy came from the package. Then only the package may change it.
pub fn is_installed() -> bool {
    let mut product = [0u16; 39];
    // SAFETY: a static string, and a buffer as long as the call demands.
    unsafe { MsiEnumRelatedProductsW(FAMILY, None, 0, PWSTR(product.as_mut_ptr())) == 0 }
}

/// `tether msi ...`
pub fn run(mut arguments: Arguments) -> Result<()> {
    let action = arguments.next().unwrap_or_default();
    let public = arguments.flag("--public");
    arguments.end()?;
    let result = take(&action, public);
    if let Err(error) = &result {
        note(&format!("tether msi {action}: {error}"));
    }
    result
}

/// Writes to Windows' event log. The installer's own log only says that something failed.
fn note(text: &str) {
    let text = HSTRING::from(text);
    // SAFETY: strings that outlive the calls, and a handle that is ours and closed once.
    unsafe {
        if let Ok(log) = RegisterEventSourceW(None, w!("Tether")) {
            let lines = [PCWSTR(text.as_ptr())];
            let _ = ReportEventW(log, EVENTLOG_ERROR_TYPE, 0, 1, None, 0, Some(&lines), None);
            let _ = DeregisterEventSource(log);
        }
    }
}

fn take(action: &str, public: bool) -> Result<()> {
    need_administrator()?;
    match action {
        "add" => add(public),
        "remove" => remove(),
        // `add` never adds a service, so one that is there stays.
        "undo" => Ok(firewall::remove()?),
        other => Err(format!("{other} is not understood").into()),
    }
}

fn add(public: bool) -> Result<()> {
    // Also makes sure that normal users cannot change the folder.
    let program = service::own_program()?;
    firewall::allow(&program, public)?;
    // An earlier installation with Install.cmd would stay in the list of apps.
    registry::remove_app()?;
    add_speaker();
    // An update keeps the service, which the package has stopped.
    if service::state() != State::Absent {
        service::register(&program)?;
        service::start()?;
    }
    Ok(())
}

/// Installs the virtual speaker if Steam has brought its driver. Without it, everything but the
/// sound of a machine without speakers works, so nothing here may stop the installation.
fn add_speaker() {
    if audio::speaker::driver().is_none() {
        return;
    }
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(audio::speaker::install()));
    match wait.recv_timeout(SPEAKER_LIMIT) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => note(&format!("the virtual speaker was not installed: {error}")),
        Err(_) => note("installing the virtual speaker took too long"),
    }
}

/// Goes on after an error, so that as much as possible is removed.
fn remove() -> Result<()> {
    crate::autostart::remove_for_all();
    let service = remove_service();
    firewall::remove()?;
    service
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_belongs_to_the_same_family() {
        let script = include_str!("../../../../scripts/msi.py");
        // SAFETY: a static string.
        let family = unsafe { FAMILY.to_string() }.unwrap();
        assert!(script.contains(&family));
    }

    #[test]
    fn nothing_happens_without_administrator_rights() {
        if crate::rights::is_elevated() {
            return;
        }
        for action in ["add", "remove", "undo"] {
            let error = take(action, false).unwrap_err();
            assert!(error.to_string().contains("administrator"));
        }
    }
}
