//! Reads the desktop's layout from Windows, and puts virtual displays on it and takes them off.

use crate::plan::{Screens, Source};
use crate::{Mode, MonitorError, Name, Result, turn};
use std::mem::size_of;
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Gdi::*;
use windows::core::PCWSTR;

pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

/// The driver's displays, and whether each is part of the desktop.
fn virtual_displays() -> Vec<(Name, bool)> {
    let mut all = Vec::new();
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: a valid structure that states its size.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut device, 0) }.as_bool() {
            break;
        }
        if text(&device.DeviceID).to_lowercase().contains("mttvdd") {
            let attached = device
                .StateFlags
                .contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP);
            all.push((device.DeviceName, attached));
        }
    }
    all
}

pub(crate) fn text(utf16: &[u16]) -> String {
    let end = utf16.iter().position(|&c| c == 0).unwrap_or(utf16.len());
    String::from_utf16_lossy(&utf16[..end])
}

/// Whether the driver is there and running.
pub fn is_installed() -> bool {
    !virtual_displays().is_empty()
}

pub fn is_attached() -> bool {
    virtual_displays().iter().any(|&(_, attached)| attached)
}

pub fn wait_until(limit: Duration, done: impl Fn() -> bool) -> Result<()> {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > limit {
            return Err(MonitorError::NotStarted);
        }
        sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[derive(Clone, Default)]
pub(crate) struct Layout {
    pub paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    pub modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

impl Layout {
    pub fn read(which: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<Self> {
        let error = |code: u32| MonitorError::Layout(code as i32);
        // The number of displays can change between the two calls.
        for _ in 0..5 {
            let (mut paths, mut modes) = (0, 0);
            // SAFETY: valid locals.
            let code = unsafe { GetDisplayConfigBufferSizes(which, &mut paths, &mut modes) };
            if code != ERROR_SUCCESS {
                return Err(error(code.0));
            }
            let mut layout = Self {
                paths: vec![Default::default(); paths as usize],
                modes: vec![Default::default(); modes as usize],
            };
            // SAFETY: both arrays have the stated lengths.
            let code = unsafe {
                QueryDisplayConfig(
                    which,
                    &mut paths,
                    layout.paths.as_mut_ptr(),
                    &mut modes,
                    layout.modes.as_mut_ptr(),
                    None,
                )
            };
            if code == ERROR_SUCCESS {
                layout.paths.truncate(paths as usize);
                layout.modes.truncate(modes as usize);
                return Ok(layout);
            }
        }
        Err(error(0))
    }

    pub fn apply(&self, flags: SET_DISPLAY_CONFIG_FLAGS) -> Result<()> {
        let flags = flags | SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
        // SAFETY: the mode indexes in the paths come from Windows or point at our own entry.
        match unsafe { SetDisplayConfig(Some(&self.paths), Some(&self.modes), flags) } {
            0 => Ok(()),
            code => Err(MonitorError::Layout(code)),
        }
    }
}

/// Goes back to the layout that Windows has saved for the displays that are plugged in.
pub(crate) fn apply_saved() -> Result<()> {
    // SAFETY: without arrays, Windows takes everything from its own database.
    match unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_USE_DATABASE_CURRENT) } {
        0 => Ok(()),
        code => Err(MonitorError::Layout(code)),
    }
}

pub(crate) fn is_active(path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0
}

fn name_of(path: &DISPLAYCONFIG_PATH_INFO) -> Option<Name> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: the header states the type and size of the structure around it.
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut source.header) };
    (code == 0).then_some(source.viewGdiDeviceName)
}

impl Screens {
    /// The layout as it is now.
    pub fn read() -> Result<Self> {
        let displays = virtual_displays();
        let all = Layout::read(QDC_ALL_PATHS)?.paths;
        let mut seen = Vec::new();
        let mut virtuals = Vec::new();
        // Each source is there once for each target that it could go to.
        for path in &all {
            let (adapter, id) = (path.sourceInfo.adapterId, path.sourceInfo.id);
            if seen.contains(&(adapter, id)) {
                continue;
            }
            seen.push((adapter, id));
            if let Some(name) = name_of(path)
                && displays.iter().any(|(n, _)| text(n) == text(&name))
            {
                virtuals.push(Source { adapter, id, name });
            }
        }
        Ok(Self {
            active: Layout::read(QDC_ONLY_ACTIVE_PATHS)?,
            all,
            virtuals,
        })
    }
}

/// The virtual displays that are part of the desktop.
pub fn attached() -> Vec<Name> {
    virtual_displays()
        .into_iter()
        .filter_map(|(name, attached)| attached.then_some(name))
        .collect()
}

/// All of the driver's displays, whether they are in use or not.
pub fn names() -> Vec<Name> {
    virtual_displays()
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// How many displays the driver has plugged in.
pub fn count() -> usize {
    Screens::read().map_or(0, |screens| screens.count())
}

/// A virtual display that is not part of the desktop, and not `taken`.
pub fn free(taken: &[Name]) -> Result<Name> {
    let screens = Screens::read()?;
    match screens.free(taken).first() {
        Some(&(name, _)) => Ok(name),
        None if screens.count() == 0 => Err(MonitorError::NotStarted),
        None => Err(MonitorError::NoneFree),
    }
}

/// Extends the desktop onto one of the free displays, to the right of all others. After an error
/// it may be there in another mode.
pub fn attach(name: &Name, mode: Mode) -> Result<()> {
    let screens = Screens::read()?;
    let path = screens.free(&[]).into_iter().find(|(n, _)| n == name);
    let (_, path) = path.ok_or(MonitorError::NoneFree)?;
    // Not saved, so that a restart brings back the layout without it.
    screens
        .with(path, mode)
        .apply(SET_DISPLAY_CONFIG_FLAGS(0))?;
    wait_until(PATIENCE, || attached().contains(name))?;
    let start = Instant::now();
    while current_mode(name) != Some(mode) {
        if start.elapsed() > PATIENCE {
            return Err(MonitorError::NoSuchMode(mode));
        }
        change_mode(name, mode);
        sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub fn current_mode(name: &Name) -> Option<Mode> {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: a NUL-terminated name, and a structure that states its size.
    unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }
        .as_bool()
        .then_some(Mode {
            width: mode.dmPelsWidth,
            height: mode.dmPelsHeight,
            hz: mode.dmDisplayFrequency,
        })
}

/// Until the next restart. Whether it worked shows in [`current_mode`].
fn change_mode(name: &Name, mode: Mode) {
    let settings = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
        dmPelsWidth: mode.width,
        dmPelsHeight: mode.height,
        dmDisplayFrequency: mode.hz,
        ..Default::default()
    };
    // SAFETY: a NUL-terminated name, and a structure that states its size.
    unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(name.as_ptr()),
            Some(&settings),
            None,
            CDS_TYPE(0),
            None,
        )
    };
}

/// Turns the real displays off, so that the desktop begins on the virtual one. Other virtual ones
/// belong to other viewers and stay, to its right. Not saved.
pub(crate) fn leave_only_virtual(name: &Name) -> Result<()> {
    let layout = Screens::read()?.alone(name);
    layout
        .ok_or(MonitorError::NotStarted)?
        .apply(SET_DISPLAY_CONFIG_FLAGS(0))
}

/// Takes virtual displays off the desktop. Their windows move to the others. Returns whether any
/// was there.
pub fn detach(names: &[Name]) -> Result<bool> {
    let screens = Screens::read()?;
    let (gone, stay): (Vec<Name>, Vec<Name>) = screens
        .attached()
        .into_iter()
        .partition(|n| names.contains(n));
    if gone.is_empty() {
        return Ok(false);
    }
    let are_gone = || attached().iter().all(|name| !gone.contains(name));
    if let Some(layout) = screens.without(&gone) {
        // Windows may have saved a layout with a virtual display, for example when the user
        // arranged them. This one becomes the usual one again, but only if it is.
        let usual = stay.is_empty() && !turn::is_taken();
        layout.apply(if usual {
            SDC_SAVE_TO_DATABASE
        } else {
            SET_DISPLAY_CONFIG_FLAGS(0)
        })?;
        wait_until(PATIENCE, are_gone)?;
        return Ok(true);
    }
    // It took the place of the real ones for a viewer. The saved layout is the one with them.
    let modes: Vec<_> = stay
        .iter()
        .filter_map(|name| Some((*name, current_mode(name)?)))
        .collect();
    apply_saved()?;
    wait_until(PATIENCE, are_gone).map_err(|_| MonitorError::OnlyDisplay)?;
    for (name, mode) in modes {
        // If this fails, the session that shows it notices and tries again.
        if !attached().contains(&name) {
            let _ = attach(&name, mode);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_layout_can_be_read_and_is_valid() {
        let layout = Layout::read(QDC_ONLY_ACTIVE_PATHS).unwrap();
        assert!(layout.paths.iter().all(is_active));
        assert!(name_of(&layout.paths[0]).is_some());
        assert_eq!(validate(&layout), 0);
    }

    /// Asks Windows whether it would take a layout, and changes nothing.
    fn validate(layout: &Layout) -> i32 {
        let flags = SDC_VALIDATE | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
        // SAFETY: only checks.
        unsafe { SetDisplayConfig(Some(&layout.paths), Some(&layout.modes), flags) }
    }

    /// Does nothing on a machine without the driver.
    #[test]
    fn windows_would_accept_our_plans() {
        let screens = Screens::read().unwrap();
        let mut planned = screens.clone();
        for (name, path) in screens.free(&[]) {
            let mode = Mode::new(1920, 1080, 60).unwrap();
            planned.active = planned.with(path, mode);
            assert_eq!(validate(&planned.active), 0);
            assert_eq!(validate(&planned.alone(&name).unwrap()), 0);
            assert_eq!(validate(&planned.without(&[name]).unwrap()), 0);
            assert_eq!(validate(&planned.usual(&screens.active, &[name])), 0);
        }
    }
}
