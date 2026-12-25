//! Shows another resolution for as long as a viewer is there.
//!
//! Nothing here is saved in Windows, so a restart always brings back the usual layout. A
//! [`Snapshot`] brings it back sooner.

use crate::layout::{self, Layout, PATIENCE, is_active, wait_until};
use crate::{Mode, MonitorError, Name, Result};
use std::mem::size_of;
use std::time::Duration;
use windows::Win32::Devices::Display::*;
use windows::Win32::Graphics::Gdi::*;
use windows::core::PCWSTR;

/// How long Windows may take to finish a change that it has already accepted.
const SETTLE: Duration = Duration::from_secs(2);

/// What a person would notice about one display.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Shown {
    adapter: (i32, u32),
    target: u32,
    position: (i32, i32),
    size: (u32, u32),
    hz: u32,
    rotation: i32,
}

fn shown(layout: &Layout) -> Vec<Shown> {
    let one = |path: &DISPLAYCONFIG_PATH_INFO| {
        // SAFETY: both sides of this union are numbers, and a wrong index finds nothing.
        let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let mode = layout.modes.get(index)?;
        // SAFETY: every side of the union is plain numbers, and the type says which one is set.
        let source = (mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .then_some(unsafe { mode.Anonymous.sourceMode })?;
        let target = &path.targetInfo;
        let rate = target.refreshRate;
        Some(Shown {
            adapter: (target.adapterId.HighPart, target.adapterId.LowPart),
            target: target.id,
            position: (source.position.x, source.position.y),
            size: (source.width, source.height),
            hz: (f64::from(rate.Numerator) / f64::from(rate.Denominator.max(1))).round() as u32,
            rotation: target.rotation.0,
        })
    };
    let mut all: Vec<_> = layout
        .paths
        .iter()
        .filter(|p| is_active(p))
        .filter_map(one)
        .collect();
    all.sort();
    all
}

/// The layout at one moment, to return to later.
pub struct Snapshot {
    layout: Layout,
    shown: Vec<Shown>,
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.shown.fmt(f)
    }
}

impl Snapshot {
    pub fn take() -> Result<Self> {
        let layout = Layout::read(QDC_ONLY_ACTIVE_PATHS)?;
        let shown = shown(&layout);
        Ok(Self { layout, shown })
    }

    fn is_current(&self) -> bool {
        Self::take().is_ok_and(|now| now.shown == self.shown)
    }

    /// Brings this layout back, without saving it. Does nothing if it is there already.
    pub fn restore(&self) -> Result<()> {
        if self.is_current() {
            return Ok(());
        }
        // Nearly always this is the same one, and it also has what a snapshot cannot hold.
        let saved = layout::apply_saved();
        if wait_until(SETTLE, || self.is_current()).is_ok() {
            return Ok(());
        }
        match self.layout.apply(SET_DISPLAY_CONFIG_FLAGS(0)) {
            Ok(()) => wait_until(PATIENCE, || self.is_current()),
            // A display was unplugged meanwhile. For the rest, the saved layout is the right one.
            Err(_) if saved.is_ok() => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// The modes that a display offers.
pub fn modes(name: &Name) -> Vec<Mode> {
    let mut all = Vec::new();
    for index in 0.. {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: a NUL-terminated name, and a structure that states its size.
        let found = unsafe {
            EnumDisplaySettingsW(
                PCWSTR(name.as_ptr()),
                ENUM_DISPLAY_SETTINGS_MODE(index),
                &mut mode,
            )
        };
        if !found.as_bool() {
            break;
        }
        // SAFETY: for a display, Windows fills in this side of the union.
        let flags = unsafe { mode.Anonymous2.dmDisplayFlags };
        let mode = (mode.dmBitsPerPel == 32 && flags & DM_INTERLACED.0 == 0)
            .then(|| Mode::new(mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency))
            .flatten();
        if let Some(mode) = mode
            && !all.contains(&mode)
        {
            all.push(mode);
        }
    }
    all
}

/// Changes the mode of a display. Windows also undoes this by itself when our process ends.
pub fn switch(name: &Name, mode: Mode) -> Result<()> {
    let settings = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
        dmPelsWidth: mode.width,
        dmPelsHeight: mode.height,
        dmDisplayFrequency: mode.hz,
        ..Default::default()
    };
    // The first call only asks whether it would work.
    for how in [CDS_TEST, CDS_FULLSCREEN] {
        // SAFETY: a NUL-terminated name, and a structure that states its size.
        let result = unsafe {
            ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), Some(&settings), None, how, None)
        };
        if result != DISP_CHANGE_SUCCESSFUL {
            return Err(MonitorError::Refused(mode));
        }
    }
    wait_until(PATIENCE, || layout::current_mode(name) == Some(mode))
        .map_err(|_| MonitorError::Refused(mode))
}

/// Moves the whole desktop onto the virtual display and turns the others off. Whoever calls this
/// needs a [`Snapshot`] from before, and restores it also after an error.
pub fn attach_alone(mode: Mode) -> Result<Name> {
    let name = crate::attach(mode)?;
    layout::leave_only_virtual()?;
    wait_until(PATIENCE, || layout::current_mode(&name) == Some(mode))
        .map_err(|_| MonitorError::NoSuchMode(mode))?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only reads. Returning to the present layout must not touch the displays.
    #[test]
    fn a_fresh_snapshot_is_current() {
        let snapshot = Snapshot::take().unwrap();
        assert!(!snapshot.shown.is_empty());
        assert!(snapshot.is_current());
        snapshot.restore().unwrap();
        let mut other = Snapshot::take().unwrap();
        other.shown[0].size.0 += 1;
        assert!(!other.is_current());
    }

    #[test]
    fn a_display_offers_its_own_mode() {
        let displays: Vec<Name> = (1..=16)
            .map(|n| {
                let mut name = [0; 32];
                for (to, from) in name
                    .iter_mut()
                    .zip(format!(r"\\.\DISPLAY{n}").encode_utf16())
                {
                    *to = from;
                }
                name
            })
            .collect();
        let used = displays
            .iter()
            .find_map(|name| Some((name, layout::current_mode(name).filter(|m| m.width > 0)?)));
        let (name, mode) = used.unwrap();
        assert!(modes(name).contains(&mode), "{mode}");
    }
}
