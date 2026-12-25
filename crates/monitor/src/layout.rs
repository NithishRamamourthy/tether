//! Puts the virtual display on the desktop and takes it off again.

use crate::{Mode, MonitorError, Name, Result};
use std::mem::size_of;
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, POINTL};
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

fn text(utf16: &[u16]) -> String {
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

fn is_virtual(path: &DISPLAYCONFIG_PATH_INFO, displays: &[(Name, bool)]) -> bool {
    name_of(path).is_some_and(|name| displays.iter().any(|(n, _)| text(n) == text(&name)))
}

/// The top right corner of the desktop's rightmost display.
fn right_edge(layout: &Layout) -> POINTL {
    let edges = layout.modes.iter().filter_map(|mode| {
        // SAFETY: every side of the union is plain numbers, and the type says which one is set.
        let source = (mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .then_some(unsafe { mode.Anonymous.sourceMode })?;
        Some(POINTL {
            x: source.position.x + source.width as i32,
            y: source.position.y,
        })
    });
    edges.max_by_key(|at| at.x).unwrap_or_default()
}

/// The desktop must not contain the virtual display yet.
pub fn attach(mode: Mode) -> Result<Name> {
    let displays = virtual_displays();
    let mut layout = Layout::read(QDC_ONLY_ACTIVE_PATHS)?;
    let mut path = Layout::read(QDC_ALL_PATHS)?
        .paths
        .into_iter()
        .find(|p| p.targetInfo.targetAvailable.as_bool() && is_virtual(p, &displays))
        .ok_or(MonitorError::NotStarted)?;
    path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
    path.sourceInfo.Anonymous.modeInfoIdx = layout.modes.len() as u32;
    // Lets Windows work out the signal from the refresh rate.
    path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    path.targetInfo.refreshRate = DISPLAYCONFIG_RATIONAL {
        Numerator: mode.hz,
        Denominator: 1,
    };
    path.targetInfo.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
    layout.modes.push(DISPLAYCONFIG_MODE_INFO {
        infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
        id: path.sourceInfo.id,
        adapterId: path.sourceInfo.adapterId,
        Anonymous: DISPLAYCONFIG_MODE_INFO_0 {
            sourceMode: DISPLAYCONFIG_SOURCE_MODE {
                width: mode.width,
                height: mode.height,
                pixelFormat: DISPLAYCONFIG_PIXELFORMAT_32BPP,
                position: right_edge(&layout),
            },
        },
    });
    layout.paths.push(path);
    // Not saved, so that a restart brings back the layout without it.
    layout.apply(SET_DISPLAY_CONFIG_FLAGS(0))?;
    wait_until(PATIENCE, is_attached)?;

    let name = virtual_displays()
        .into_iter()
        .find_map(|(name, attached)| attached.then_some(name))
        .ok_or(MonitorError::NotStarted)?;
    let start = Instant::now();
    while current_mode(&name) != Some(mode) {
        if start.elapsed() > PATIENCE {
            return Err(MonitorError::NoSuchMode(mode));
        }
        change_mode(&name, mode);
        sleep(Duration::from_millis(200));
    }
    Ok(name)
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

/// Turns every other display off, so that the desktop is on the virtual one. Not saved.
pub(crate) fn leave_only_virtual() -> Result<()> {
    let displays = virtual_displays();
    let mut layout = Layout::read(QDC_ONLY_ACTIVE_PATHS)?;
    for path in &mut layout.paths {
        if !is_virtual(path, &displays) {
            path.flags &= !DISPLAYCONFIG_PATH_ACTIVE;
            continue;
        }
        // SAFETY: Windows filled in the index, and the check covers a path without one.
        let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
        if let Some(mode) = layout.modes.get_mut(index)
            && mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
        {
            // The first display of a desktop is where its coordinates begin.
            mode.Anonymous.sourceMode.position = POINTL::default();
        }
    }
    if !layout.paths.iter().any(is_active) {
        return Err(MonitorError::NotStarted);
    }
    layout.apply(SET_DISPLAY_CONFIG_FLAGS(0))
}

pub fn detach() -> Result<bool> {
    if !is_attached() {
        return Ok(false);
    }
    let displays = virtual_displays();
    let mut layout = Layout::read(QDC_ONLY_ACTIVE_PATHS)?;
    for path in &mut layout.paths {
        if is_virtual(path, &displays) {
            path.flags &= !DISPLAYCONFIG_PATH_ACTIVE;
        }
    }
    if !layout.paths.iter().any(is_active) {
        // It took the place of the others for a viewer. The saved layout is the one with them.
        apply_saved()?;
        return wait_until(PATIENCE, || !is_attached())
            .map(|()| true)
            .map_err(|_| MonitorError::OnlyDisplay);
    }
    layout.apply(SDC_SAVE_TO_DATABASE)?;
    wait_until(PATIENCE, || !is_attached())?;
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
        assert!(right_edge(&layout).x > 0);
        let flags = SDC_VALIDATE | SDC_USE_SUPPLIED_DISPLAY_CONFIG;
        // SAFETY: only checks what Windows itself has just returned.
        let code = unsafe { SetDisplayConfig(Some(&layout.paths), Some(&layout.modes), flags) };
        assert_eq!(code, 0);
    }
}
