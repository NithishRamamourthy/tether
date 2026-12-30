//! Shows another resolution for as long as a viewer is there.
//!
//! Nothing here is saved in Windows, so a restart always brings back the usual layout. A
//! [`Snapshot`] brings it back sooner.

use crate::layout::{self, Layout, PATIENCE, is_active, wait_until};
use crate::plan::Screens;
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

/// The real displays at one moment, to return to later. Virtual ones come and go meanwhile, with
/// their viewers.
pub struct Snapshot {
    layout: Layout,
    shown: Vec<Shown>,
    /// The virtual ones that were part of the desktop.
    virtuals: Vec<Name>,
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.shown.fmt(f)
    }
}

impl Snapshot {
    pub fn take() -> Result<Self> {
        let screens = Screens::read()?;
        let layout = screens.usual(&screens.active, &[]);
        let shown = shown(&layout);
        if shown.is_empty() {
            return Err(MonitorError::OnlyDisplay);
        }
        let virtuals = screens.attached();
        Ok(Self {
            layout,
            shown,
            virtuals,
        })
    }

    /// Whether the real displays are like that, with no virtual one but those in `keep`. One of
    /// these that Windows has dropped comes back by itself.
    fn is_current(&self, keep: &[Name]) -> bool {
        Self::take().is_ok_and(|now| {
            now.shown == self.shown && now.virtuals.iter().all(|name| keep.contains(name))
        })
    }

    /// Brings the real displays back, and leaves of the virtual ones only those in `keep`. Does
    /// not save anything. Does nothing if all is like that already.
    pub fn restore(&self, keep: &[Name]) -> Result<()> {
        if self.is_current(keep) {
            return Ok(());
        }
        let attached = layout::attached();
        if attached.iter().any(|name| keep.contains(name)) {
            // The saved layout does not have those that stay.
            let layout = Screens::read()?.usual(&self.layout, keep);
            if layout.apply(SET_DISPLAY_CONFIG_FLAGS(0)).is_ok()
                && wait_until(PATIENCE, || self.is_current(keep)).is_ok()
            {
                return Ok(());
            }
            // The real displays matter more. The viewers of the others bring theirs back.
        }
        // Nearly always this is the same one, and it also has what a snapshot cannot hold.
        let saved = layout::apply_saved();
        if wait_until(SETTLE, || self.is_current(keep)).is_ok() {
            return Ok(());
        }
        match self.layout.apply(SET_DISPLAY_CONFIG_FLAGS(0)) {
            Ok(()) => wait_until(PATIENCE, || self.is_current(keep)),
            // A display was unplugged meanwhile. For the rest, the saved layout is the right one.
            Err(_) if saved.is_ok() => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Makes this the layout that Windows returns to, without any virtual display.
    pub(crate) fn make_usual(&self) -> Result<()> {
        self.layout.apply(SDC_SAVE_TO_DATABASE)?;
        wait_until(PATIENCE, || self.is_current(&[]))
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

/// Moves the desktop onto a virtual display and turns the real ones off. Those of other viewers
/// stay. Whoever calls this needs a [`Snapshot`] from before, and restores it also after an error.
/// `taken` as in [`crate::attach_beside`]. Only the exact mode is good enough here, because the
/// real displays would show the viewer's picture just as badly as another one.
pub fn attach_alone(mode: Mode, taken: &[Name]) -> Result<Name> {
    let name = crate::attach_beside(mode, taken, |_| Ok::<_, MonitorError>(()))?;
    let fits = || {
        layout::current_mode(&name).is_some_and(|now| {
            (now.width, now.height) == (mode.width, mode.height) && now.hz.abs_diff(mode.hz) <= 1
        })
    };
    if !fits() {
        layout::detach(&[name])?;
        return Err(MonitorError::NoSuchMode(mode));
    }
    layout::leave_only_virtual(&name)?;
    wait_until(PATIENCE, fits).map_err(|_| MonitorError::NoSuchMode(mode))?;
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
        let here = snapshot.virtuals.clone();
        assert!(snapshot.is_current(&here));
        snapshot.restore(&here).unwrap();
        let mut other = Snapshot::take().unwrap();
        other.shown[0].size.0 += 1;
        assert!(!other.is_current(&here));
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
