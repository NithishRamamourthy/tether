//! The optional Windows service. It starts when Windows does, and keeps [`crate::agent`] running
//! in the session at this machine's screen. Nothing from the network or from the user's programs
//! reaches it; it only presses Ctrl+Alt+Del when the agent says so.

mod keeper;
pub mod launch;

use crate::{agent, rights, vault};
use keeper::{Keeper, Order};
use launch::Child;
use std::ffi::c_void;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_EXISTS,
    ERROR_SERVICE_NOT_ACTIVE, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::{Error, HSTRING, PCWSTR, PWSTR, Result, w};

const NAME: PCWSTR = w!("Tether");
const TITLE: PCWSTR = w!("Tether");
const DESCRIPTION: &str =
    "Lets paired devices reach this device before anyone signs in, and shows them the lock screen.";
/// In milliseconds. The agent needs up to three seconds to end.
const END_LIMIT: u32 = 5000;
/// Longer than it takes to end the agent, by force if need be.
const STOP_LIMIT: Duration = Duration::from_secs(20);
/// Holding the keys down must not flood Windows.
const ATTENTION_INTERVAL: Duration = Duration::from_secs(1);
/// Services have no other access rights to it than this.
const DELETE: u32 = 0x0001_0000;

// ---- Running ----

struct Control {
    /// Signalled when the session at the screen may have changed, or the service must stop.
    event: OwnedHandle,
    stop: AtomicBool,
}

static CONTROL: OnceLock<Control> = OnceLock::new();

/// Only Windows starts this. Returns when the service has stopped.
pub fn run() -> crate::Result<()> {
    rights::restrict_libraries()?;
    // SAFETY: a new event, which is ours.
    let event = unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None)?.0) };
    let _ = CONTROL.set(Control {
        event,
        stop: AtomicBool::new(false),
    });
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(NAME.0.cast_mut()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: a table that ends with an empty entry. Windows only reads the name.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
        .map_err(|_| "only Windows can start the service")?;
    Ok(())
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    // SAFETY: the handler is static and gets no pointer from us.
    let Ok(status) = (unsafe { RegisterServiceCtrlHandlerExW(NAME, Some(on_control), None) })
    else {
        return;
    };
    let report = |state, accepts, code| {
        let status_now = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: accepts,
            dwWin32ExitCode: code,
            dwWaitHint: STOP_LIMIT.as_millis() as u32,
            ..Default::default()
        };
        // SAFETY: the handle from above and a valid structure.
        let _ = unsafe { SetServiceStatus(status, &status_now) };
    };
    let Ok(folder) = vault::open() else {
        // Without a safe folder there is nowhere to write the reason. Windows notes the code.
        return report(SERVICE_STOPPED, 0, 5);
    };
    let accepts = SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE;
    report(SERVICE_RUNNING, accepts, 0);
    let result = own_program().and_then(|program| keep_running(&program, &folder));
    if let Err(error) = &result {
        vault::log(&folder, &format!("service stopped: {error}"));
    }
    report(SERVICE_STOPPED, 0, u32::from(result.is_err()));
}

unsafe extern "system" fn on_control(control: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    const NOT_IMPLEMENTED: u32 = 120;
    let Some(ours) = CONTROL.get() else {
        return NOT_IMPLEMENTED;
    };
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => ours.stop.store(true, SeqCst),
        SERVICE_CONTROL_SESSIONCHANGE => {}
        SERVICE_CONTROL_INTERROGATE => return 0,
        _ => return NOT_IMPLEMENTED,
    }
    // SAFETY: our own event, which is never closed.
    let _ = unsafe { SetEvent(HANDLE(ours.event.as_raw_handle())) };
    0
}

fn active_session() -> Option<u32> {
    // SAFETY: a plain call.
    Some(unsafe { WTSGetActiveConsoleSessionId() }).filter(|&session| session != u32::MAX)
}

fn keep_running(program: &Path, folder: &Path) -> crate::Result<()> {
    let control = CONTROL.get().ok_or("not started as a service")?;
    vault::log(folder, "service started");
    let clock = Instant::now();
    let mut keeper = Keeper::default();
    let mut child: Option<Child> = None;
    while !control.stop.load(SeqCst) {
        let now = clock.elapsed();
        match keeper.decide(now, active_session()) {
            Order::Nothing => {}
            Order::Stop => {
                if let Some(mut child) = child.take() {
                    child.stop(END_LIMIT);
                }
                keeper.stopped();
                continue;
            }
            Order::Start(session) => match launch::start(program, "agent", Some(session)) {
                Ok((started, output)) => {
                    keeper.started(now, session);
                    child = Some(started);
                    let folder = folder.to_path_buf();
                    std::thread::spawn(move || listen(output, &folder));
                }
                Err(error) => {
                    vault::log(folder, &format!("the agent did not start: {error}"));
                    keeper.did_not_start(now, session);
                }
            },
        }
        let mut handles = vec![HANDLE(control.event.as_raw_handle())];
        handles.extend(child.as_ref().map(Child::handle));
        let wait = keeper.wait(clock.elapsed()).as_millis() as u32 + 1;
        // SAFETY: open handles.
        let woken = unsafe { WaitForMultipleObjects(&handles, false, wait) };
        if woken.0 == WAIT_OBJECT_0.0 + 1 {
            child = None;
            keeper.ended(clock.elapsed());
        }
    }
    if let Some(mut child) = child {
        child.stop(END_LIMIT);
    }
    vault::log(folder, "service stopped");
    Ok(())
}

/// Until the agent ends. Whatever else it says means nothing.
fn listen(mut output: impl Read, folder: &Path) {
    let mut last: Option<Instant> = None;
    let mut byte = [0];
    while output.read_exact(&mut byte).is_ok() {
        if byte != [agent::ATTENTION] || last.is_some_and(|t| t.elapsed() < ATTENTION_INTERVAL) {
            continue;
        }
        last = Some(Instant::now());
        if let Err(error) = launch::press_secure_attention() {
            vault::log(folder, &format!("Ctrl+Alt+Del: {error}"));
        }
    }
}

// ---- Installing ----

/// This program, if it is the installed one, and normal users cannot change it. Otherwise any of their programs
/// could put another one in its place, which would then run with all rights.
pub fn own_program() -> crate::Result<PathBuf> {
    let program = std::env::current_exe()?;
    let folder = program.parent().ok_or("this program has no folder")?;
    // The folders above are Windows' own then.
    if crate::install::is_installed_copy() && rights::is_safe_program_folder(folder)? {
        Ok(program)
    } else {
        Err("only the installed copy can run as a service, because normal users could change this one. Install Tether first".into())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Absent,
    /// Installed, but someone stopped it.
    Stopped,
    Running,
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(rights: u32) -> Result<Handle> {
    // SAFETY: a plain call. The handle is ours.
    unsafe { OpenSCManagerW(None, None, rights) }.map(Handle)
}

/// Returns `None` if there is no such service.
fn open(rights: u32) -> Result<Option<Handle>> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    // SAFETY: a live handle and a static name. The new handle is ours.
    match unsafe { OpenServiceW(manager.0, NAME, rights) } {
        Ok(service) => Ok(Some(Handle(service))),
        Err(e) if is(&e, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(None),
        Err(e) => Err(e),
    }
}

fn is(error: &Error, code: windows::Win32::Foundation::WIN32_ERROR) -> bool {
    error.code() == code.to_hresult()
}

fn current(service: &Handle) -> Result<SERVICE_STATUS_CURRENT_STATE> {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: a live handle and a valid local.
    unsafe { QueryServiceStatus(service.0, &mut status) }?;
    Ok(status.dwCurrentState)
}

/// Any user may ask.
pub fn state() -> State {
    let Ok(Some(service)) = open(SERVICE_QUERY_STATUS) else {
        return State::Absent;
    };
    match current(&service) {
        Ok(SERVICE_STOPPED) | Err(_) => State::Stopped,
        Ok(_) => State::Running,
    }
}

fn wait_for(service: &Handle, wanted: SERVICE_STATUS_CURRENT_STATE) -> crate::Result<()> {
    let start = Instant::now();
    while current(service)? != wanted {
        if start.elapsed() > STOP_LIMIT {
            return Err("Windows did not start or stop the service in time".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Registers `program` as the service, or changes the one that is there. It does not start yet.
pub fn register(program: &Path) -> Result<()> {
    let line = HSTRING::from(launch::command_line(program, "service run"));
    let manager = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    // SAFETY: live handles, and strings and structures that outlive the calls.
    unsafe {
        let made = CreateServiceW(
            manager.0,
            NAME,
            TITLE,
            SERVICE_CHANGE_CONFIG | SERVICE_START,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            &line,
            None,
            None,
            None,
            // The system's own account.
            None,
            None,
        );
        let service = match made {
            Ok(service) => Handle(service),
            Err(e) if is(&e, ERROR_SERVICE_EXISTS) => {
                let service = Handle(OpenServiceW(
                    manager.0,
                    NAME,
                    SERVICE_CHANGE_CONFIG | SERVICE_START,
                )?);
                ChangeServiceConfigW(
                    service.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    &line,
                    None,
                    None,
                    None,
                    w!("LocalSystem"),
                    None,
                    TITLE,
                )?;
                service
            }
            Err(e) => return Err(e),
        };
        let mut words: Vec<u16> = DESCRIPTION.encode_utf16().chain([0]).collect();
        let description = SERVICE_DESCRIPTIONW {
            lpDescription: PWSTR(words.as_mut_ptr()),
        };
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_DESCRIPTION,
            Some((&raw const description).cast()),
        )?;
        // If the service itself crashes, Windows starts it again.
        let mut actions = [5000, 30_000, 60_000].map(|delay| SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: delay,
        });
        let failures = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 24 * 60 * 60,
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
            ..Default::default()
        };
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some((&raw const failures).cast()),
        )
    }
}

pub fn start() -> crate::Result<()> {
    let service = open(SERVICE_START | SERVICE_QUERY_STATUS)?.ok_or("there is no service")?;
    // SAFETY: a live handle.
    match unsafe { StartServiceW(service.0, None) } {
        Err(e) if !is(&e, ERROR_SERVICE_ALREADY_RUNNING) => return Err(e.into()),
        _ => {}
    }
    wait_for(&service, SERVICE_RUNNING)
}

/// Returns whether it was running.
pub fn stop() -> crate::Result<bool> {
    let Some(service) = open(SERVICE_STOP | SERVICE_QUERY_STATUS)? else {
        return Ok(false);
    };
    let mut status = SERVICE_STATUS::default();
    // SAFETY: a live handle and a valid local.
    match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } {
        Err(e) if is(&e, ERROR_SERVICE_NOT_ACTIVE) => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(()) => {}
    }
    wait_for(&service, SERVICE_STOPPED)?;
    Ok(true)
}

/// Stops and removes the service, if there is one.
pub fn unregister() -> crate::Result<()> {
    stop()?;
    if let Some(service) = open(DELETE)? {
        // SAFETY: a live handle.
        unsafe { DeleteService(service.0) }?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_for_the_state_needs_no_rights() {
        let _ = state();
        assert!(active_session().is_some());
    }

    /// The tests lie in a folder that belongs to the user, as the portable copy does.
    #[test]
    fn a_portable_copy_cannot_become_a_service() {
        let error = own_program().unwrap_err().to_string();
        assert!(error.contains("Install Tether first"), "{error}");
    }

    #[test]
    fn other_output_of_the_agent_is_ignored() {
        // Nothing here asks for Ctrl+Alt+Del, or it would be pressed.
        assert!(!b"frame\n\0\xff".contains(&agent::ATTENTION));
        listen(&b"frame\n\0\xff"[..], Path::new("nowhere"));
    }
}
