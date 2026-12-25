//! The virtual display that lets a viewer serve as another monitor of this machine.

use crate::matching::Matched;
use monitor::{Mode, Name, Removal};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE,
    WaitForSingleObject,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR, w};

/// A viewer that lost its connection usually returns within this time. Taking the display away
/// at once would throw its windows onto the other displays for nothing.
const GRACE: Duration = Duration::from_secs(10);

pub type Result<T> = std::result::Result<T, SecondError>;

#[derive(Debug, thiserror::Error)]
pub enum SecondError {
    #[error(transparent)]
    Monitor(#[from] monitor::MonitorError),
    #[error(transparent)]
    Media(#[from] media::MediaError),
    #[error(
        "the virtual display driver was not allowed on the host; to try again, run `tether display install` there"
    )]
    Refused,
    #[error(
        "the virtual display driver could not be installed; `tether display install-now 1920 1080 60` in an administrator's terminal on the host shows why"
    )]
    Install,
    #[error(
        "the host needs a display driver for this; install it there, on Tether's page for that device"
    )]
    NoDriver,
    #[error("no display has the size or refresh rate that the viewer asked for")]
    Mode,
    #[error("could not start a helper: {0}")]
    Helper(#[from] std::io::Error),
    #[error(transparent)]
    Windows(#[from] windows::core::Error),
}

/// Outlives the sessions, so that the display can stay while a viewer reconnects.
#[derive(Clone, Debug, Default)]
pub struct SecondMonitor(pub(crate) Arc<Mutex<State>>);

#[derive(Debug, Default)]
pub(crate) struct State {
    pub display: Option<Attached>,
    /// The layout changed for a viewer that controls this machine. Never together with `display`.
    pub matched: Option<Matched>,
    /// The person at this machine said no. Do not let a viewer ask over and over.
    refused: bool,
    /// Counts the sessions, so that a waiting removal notices a new one.
    pub uses: u64,
}

#[derive(Debug)]
pub(crate) struct Attached {
    mode: Mode,
    name: Name,
    removal: Removal,
    guard: Child,
}

impl Drop for Attached {
    fn drop(&mut self) {
        // If this fails, the guard gets to try once this process ends.
        if monitor::detach().is_ok() {
            let _ = self.guard.kill();
            let _ = self.guard.wait();
        }
    }
}

impl State {
    fn clear(&mut self) {
        self.matched = None;
        self.display = None;
    }
}

impl SecondMonitor {
    /// Adds the display, and installs the driver first if the person here agrees. Slow.
    pub(crate) fn open(&self, mode: Mode) -> Result<Name> {
        let mut state = crate::shared::lock(&self.0);
        state.uses += 1;
        // Removing the second monitor saves the layout, so the original one must be back first.
        state.matched = None;
        if let Some(display) = &state.display
            && display.mode == mode
            && monitor::is_attached()
        {
            return Ok(display.name);
        }
        state.display = None;
        if !monitor::is_installed() {
            // With the rights of Windows itself there would be no question to the person there.
            if crate::desktop::is_system() {
                return Err(SecondError::NoDriver);
            }
            if state.refused {
                return Err(SecondError::Refused);
            }
            let installed = install(mode);
            state.refused = matches!(installed, Err(SecondError::Refused));
            installed?;
        }
        let removal = Removal::watch()?;
        // First the guard, so that the display is never there without one.
        let mut guard = Command::new(std::env::current_exe()?)
            .args(["display", "guard", &std::process::id().to_string()])
            // Whoever started us may watch our output, to see when we end.
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()?;
        match monitor::attach(mode) {
            Ok(name) => {
                state.display = Some(Attached {
                    mode,
                    name,
                    removal,
                    guard,
                });
                Ok(name)
            }
            Err(error) => {
                let _ = guard.kill();
                let _ = guard.wait();
                Err(error.into())
            }
        }
    }

    /// Adds the second monitor again if Windows dropped it, which it does when a program leaves an
    /// exclusive full screen. Returns whether the display is there. It is not if a person here
    /// removed it. Slow.
    pub(crate) fn bring_back(&self) -> bool {
        let state = crate::shared::lock(&self.0);
        let Some(display) = &state.display else {
            return false;
        };
        if display.removal.is_wanted() {
            return false;
        }
        // The session's threads know it by its name.
        monitor::is_attached()
            || monitor::attach_again(display.mode).is_ok_and(|name| name == display.name)
    }

    /// Removes the display now, or soon unless a viewer comes back for it.
    pub(crate) fn release(&self, now: bool) {
        if now {
            crate::shared::lock(&self.0).clear();
            return;
        }
        let uses = crate::shared::lock(&self.0).uses;
        let state = self.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            let mut state = crate::shared::lock(&state);
            if state.uses == uses {
                state.clear();
            }
        });
    }
}

/// Installs the driver after Windows has asked the person at this machine.
pub fn install(mode: Mode) -> Result<()> {
    let Mode { width, height, hz } = mode;
    as_administrator(&format!("display install-now {width} {height} {hz}"))
}

pub fn uninstall() -> Result<()> {
    as_administrator("display uninstall-now")
}

/// Runs this program once more, with administrator rights, and waits for it.
pub(crate) fn as_administrator(arguments: &str) -> Result<()> {
    let program = HSTRING::from(std::env::current_exe()?.as_path());
    let arguments = HSTRING::from(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let mut code = 1;
    // SAFETY: the structure states its size, and its strings outlive the call. The process
    // handle is ours, and is closed once.
    unsafe {
        // The shell wants COM. If it is there already, all the better.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteExW(&mut info).map_err(|error| {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                SecondError::Refused
            } else {
                error.into()
            }
        })?;
        WaitForSingleObject(info.hProcess, INFINITE);
        let result = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        result?;
    }
    if code == 0 {
        Ok(())
    } else {
        Err(SecondError::Install)
    }
}

/// Waits for a process to end, in whatever way.
pub(crate) fn wait_for_end(process: u32) -> Result<()> {
    // SAFETY: plain calls; the handle is ours and closed once.
    unsafe {
        if let Ok(host) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            let ended = WaitForSingleObject(host, INFINITE) == WAIT_OBJECT_0;
            let _ = CloseHandle(host);
            if !ended {
                return Err(windows::core::Error::from_thread().into());
            }
        }
    }
    Ok(())
}

/// Waits for the host process to end, in whatever way, and then removes the display.
pub fn guard(process: u32) -> Result<()> {
    wait_for_end(process)?;
    for _ in 0..10 {
        if monitor::detach().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    monitor::detach()?;
    Ok(())
}
