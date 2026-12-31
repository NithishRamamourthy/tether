//! The virtual displays that let viewers serve as more monitors of this machine.

use crate::held::{Held, Shelf};
use crate::matching::Matched;
use crate::screens::{Screens, Windows, Wish};
use crate::shared::lock;
use media::Display;
use monitor::{Mode, Name, Several};
use net::{Device, DeviceId};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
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
        "the virtual display driver could not be installed; restart the host before you try again, then `tether display install-now 1920 1080 60` in an administrator's terminal there shows why"
    )]
    Install,
    #[error(
        "the host needs a display driver for this; install it there, on Tether's page for that device"
    )]
    NoDriver,
    #[error("this machine has only one extra display, and {0} uses it")]
    Taken(String),
    #[error("all extra displays of this machine are in use, by {0}")]
    AllTaken(String),
    #[error(
        "the driver was not set up for several displays; `tether display prepare-now` in an administrator's terminal shows why"
    )]
    Prepare,
    #[error("no display has the size or refresh rate that the viewer asked for")]
    Mode,
    #[error("could not start a helper: {0}")]
    Helper(#[from] std::io::Error),
    #[error(transparent)]
    Windows(#[from] windows::core::Error),
}

/// What was changed about this machine's displays, for all viewers. Outlives the sessions, so that
/// it can stay while a viewer reconnects.
#[derive(Clone, Debug, Default)]
pub struct SecondMonitor(pub(crate) Arc<Inner>);

#[derive(Debug, Default)]
pub(crate) struct Inner {
    /// Locked for as long as Windows takes to change its displays.
    pub state: Mutex<State>,
    /// The virtual display that stands in for the real ones. Never locked for long.
    pub stand_in: Mutex<Option<Name>>,
}

/// The order matters when all goes at once: the real displays come back before the layout without
/// the virtual ones is saved.
#[derive(Debug)]
pub(crate) struct State {
    /// The layout changed for a viewer that controls this machine.
    pub matched: Held<Matched>,
    /// The second monitors, one for each device that is one.
    pub displays: Shelf<Attached>,
    pub screens: Arc<dyn Screens>,
    /// The person at this machine said no. Do not let a viewer ask over and over.
    refused: bool,
}

impl Default for State {
    fn default() -> Self {
        Self::new(Arc::new(Windows::default()))
    }
}

#[derive(Debug)]
pub(crate) struct Attached {
    /// What the viewer asked for, and what the driver had.
    wanted: Mode,
    mode: Mode,
    pub name: Name,
    removal: Box<dyn Wish>,
    screens: Arc<dyn Screens>,
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.screens.detach(&self.name);
    }
}

impl Attached {
    fn opened(&self) -> Opened {
        let Self { wanted, mode, .. } = self;
        let notice = (wanted != mode).then(|| {
            format!(
                "The other device's extra display has no {wanted} yet, so it is {mode}. That \
                 changes when the other device has restarted."
            )
        });
        Opened {
            name: self.name,
            notice,
        }
    }
}

/// A second monitor that is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Opened {
    pub name: Name,
    /// Something that the person at the viewer should know.
    pub notice: Option<String>,
}

/// What a device left behind, for [`State::expire`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Left {
    matched: Option<u64>,
    display: Option<u64>,
}

impl Inner {
    /// Changes the state. Whoever captures learns at once which display to look at.
    pub fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = lock(&self.state);
        let result = change(&mut state);
        *lock(&self.stand_in) = state.matched.get().and_then(Matched::stand_in);
        result
    }
}

impl State {
    pub fn new(screens: Arc<dyn Screens>) -> Self {
        Self {
            matched: Held::default(),
            displays: Shelf::default(),
            screens,
            refused: false,
        }
    }

    /// The virtual displays that belong to viewers, even if Windows has dropped one just now.
    pub fn taken(&self) -> Vec<Name> {
        let stand_in = self.matched.get().and_then(Matched::stand_in);
        let seconds = self.displays.all().map(|(display, ..)| display.name);
        seconds.chain(stand_in).collect()
    }

    /// Sees to it that a virtual display is free. If all belong to viewers that are here, the
    /// error says to whom.
    pub fn make_room(&mut self) -> Result<()> {
        let count = self.screens.count();
        loop {
            let mut used = self.taken();
            let strays = self.screens.attached();
            let strays: Vec<_> = strays.into_iter().filter(|n| !used.contains(n)).collect();
            used.extend(&strays);
            if used.len() < count.max(1) {
                return Ok(());
            }
            // Whoever is away may lose it, and so may nobody's, which only a crash leaves.
            let mut all = self.displays.all();
            let away = all.find_map(|(_, owner, here)| (!here).then_some(owner.id));
            drop(all);
            if let Some(id) = away {
                self.displays.clear(id);
                continue;
            }
            let stand_in = self.matched.get().and_then(Matched::stand_in);
            if stand_in.is_some() && self.matched.owner().is_some_and(|(_, here)| !here) {
                self.matched.clear();
                continue;
            }
            if let Some(stray) = strays.first() {
                self.screens.detach(stray)?;
                continue;
            }
            let mut names: Vec<_> = self.displays.all().map(|(_, o, _)| &*o.name).collect();
            if stand_in.is_some() {
                names.extend(self.matched.owner().map(|(owner, _)| &*owner.name));
            }
            names.sort_unstable();
            let names = names.join(", ");
            return Err(if count > 1 {
                SecondError::AllTaken(names)
            } else {
                SecondError::Taken(names)
            });
        }
    }

    pub fn open(&mut self, device: &Device, mode: Mode) -> Result<Opened> {
        self.matched.clear_if_of(device.id);
        if let Some(display) = self.displays.resume(device.id)
            && display.wanted == mode
            && self.screens.attached().contains(&display.name)
        {
            return Ok(display.opened());
        }
        self.displays.clear(device.id);
        if !self.screens.is_installed() {
            // With the rights of Windows itself there would be no question to the person there.
            if crate::desktop::is_system() {
                return Err(SecondError::NoDriver);
            }
            if self.refused {
                return Err(SecondError::Refused);
            }
            let installed = self.screens.install(mode);
            self.refused = matches!(installed, Err(SecondError::Refused));
            installed?;
        }
        self.make_room()?;
        let (name, removal) = self.screens.attach(mode, &self.taken())?;
        let attached = Attached {
            wanted: mode,
            mode: self.screens.current_mode(&name).unwrap_or(mode),
            name,
            removal,
            screens: self.screens.clone(),
        };
        let opened = attached.opened();
        self.displays.give(attached, device);
        Ok(opened)
    }

    pub fn bring_back(&self, id: DeviceId) -> bool {
        let Some(display) = self.displays.get(id) else {
            return false;
        };
        if display.removal.is_wanted() {
            return false;
        }
        // The session's threads know it by its name.
        let Attached { name, mode, .. } = display;
        self.screens.attached().contains(name) || self.screens.attach_again(name, *mode).is_ok()
    }

    /// Undoes at once what was changed for this device.
    pub fn end(&mut self, id: DeviceId) {
        self.matched.clear_if_of(id);
        self.displays.clear(id);
    }

    /// The device is gone, but may come back. `None` if it had nothing.
    pub fn leave(&mut self, id: DeviceId) -> Option<Left> {
        let left = Left {
            matched: self.matched.leave(id),
            display: self.displays.leave(id),
        };
        (left.matched.is_some() || left.display.is_some()).then_some(left)
    }

    /// Undoes what the device left, unless it has been back since.
    pub fn expire(&mut self, id: DeviceId, left: Left) {
        if let Some(left) = left.matched {
            self.matched.expire(left);
        }
        if let Some(left) = left.display {
            self.displays.expire(id, left);
        }
    }
}

impl SecondMonitor {
    pub(crate) fn stand_in(&self) -> Option<Display> {
        lock(&self.0.stand_in).map(Display::named)
    }

    /// The second monitor that this device has now.
    pub(crate) fn display_of(&self, id: DeviceId) -> Option<Name> {
        lock(&self.0.state)
            .displays
            .get(id)
            .map(|display| display.name)
    }

    /// Adds a display for this device, and installs the driver first if the person here agrees.
    /// Slow.
    pub(crate) fn open(&self, device: &Device, mode: Mode) -> Result<Opened> {
        self.0.change(|state| state.open(device, mode))
    }

    /// Adds the device's second monitor again if Windows dropped it, which it does when a program
    /// leaves an exclusive full screen. Returns whether the display is there. It is not if a
    /// person here removed it. Slow.
    pub(crate) fn bring_back(&self, id: DeviceId) -> bool {
        lock(&self.0.state).bring_back(id)
    }

    /// Undoes what was changed for this device, now or soon unless it comes back. Others keep
    /// what they have.
    pub(crate) fn release(&self, id: DeviceId, now: bool) {
        if now {
            self.0.change(|state| state.end(id));
            return;
        }
        let Some(left) = self.0.change(|state| state.leave(id)) else {
            return;
        };
        let inner = self.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            inner.change(|state| state.expire(id, left));
        });
    }
}

/// Installs the driver after Windows has asked the person at this machine.
pub fn install(mode: Mode) -> Result<()> {
    let Mode { width, height, hz } = mode;
    as_administrator(&format!("display install-now {width} {height} {hz}"))
}

/// Sets an installed driver up for several displays, after Windows has asked the person here. All
/// virtual displays must be unused. Tells how many there are now.
pub fn prepare() -> Result<Several> {
    if !monitor::is_installed() {
        return Err(monitor::MonitorError::NotInstalled.into());
    }
    if monitor::is_attached() {
        return Err(monitor::MonitorError::InUse.into());
    }
    as_administrator("display prepare-now").map_err(|error| match error {
        SecondError::Install => SecondError::Prepare,
        error => error,
    })?;
    Ok(monitor::several())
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
    match code as i32 {
        0 => Ok(()),
        monitor::UNFINISHED => Err(monitor::MonitorError::Unfinished.into()),
        _ => Err(SecondError::Install),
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

/// Waits for the host process to end, in whatever way, and then removes all its displays.
pub fn guard(process: u32) -> Result<()> {
    crate::screens::guard(process)
}

#[cfg(test)]
mod tests;
