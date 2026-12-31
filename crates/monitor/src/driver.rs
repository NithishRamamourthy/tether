//! Installs and removes Virtual Display Driver. Both need administrator rights.

use crate::layout::{self, wait_until};
use crate::{Mode, MonitorError, Result, Snapshot, settings};
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, w};

const HARDWARE_ID: &str = r"Root\MttVDD";
/// How long the driver may take until its first display is there, and then until all are.
const START_LIMIT: Duration = Duration::from_secs(20);
const COUNT_LIMIT: Duration = Duration::from_secs(10);
/// How long Windows may take until it extends the desktop onto new displays.
const EXTEND_LIMIT: Duration = Duration::from_secs(5);

/// Release 26.12.3. The hashes catch a damaged or mixed-up folder. Windows itself checks the
/// signature.
const INF: &str = "MttVDD.inf";
const FILES: [(&str, &str); 3] = [
    (
        INF,
        "2cb2bbf71a3174bc37e5e12be245eb8b767b6b3aac0ab2b36da55ccc61f943b9",
    ),
    (
        "MttVDD.dll",
        "b0e39e6ea01171f1dca7b047d09100400f40883ce6a4fe1b37eb80ac095d7828",
    ),
    (
        "MttVDD.cat",
        "ee3501e3120210e16cf198b57cac55b23f4ad41a58f597199d99c47d6a5f5ac8",
    ),
];

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| MonitorError::File(path.display().to_string(), e))
}

/// Checks the driver's files and returns the path that Windows wants.
fn checked(folder: &Path) -> Result<PathBuf> {
    for (name, expected) in FILES {
        let path = folder.join(name);
        let bytes = std::fs::read(&path).unwrap_or_default();
        let hash = ring::digest::digest(&ring::digest::SHA256, &bytes);
        let hash: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        if hash != expected {
            return Err(MonitorError::BadFile(path.display().to_string()));
        }
    }
    Ok(folder.join(INF))
}

/// Installs the driver from `folder`, set up for one display that offers `mode`. It is not used
/// yet. Windows usually extends the desktop onto every new display at once, which is a lot for a
/// graphics driver, so there are more only once a person allows several.
///
/// It tries only once until Windows restarts, and never on top of what an earlier try has left:
/// on one PC the first try made the graphics driver time out, and the second froze Windows.
pub fn install(folder: &Path, mode: Mode) -> Result<()> {
    if layout::is_installed() {
        return Ok(());
    }
    let inf = checked(folder)?;
    let original = String::from_utf8_lossy(&read(&folder.join("vdd_settings.xml"))?).into_owned();
    let text = settings::with_usual_modes(&original)
        .and_then(|text| settings::with_mode(&text, mode))
        .ok_or_else(|| MonitorError::Settings(INF.into()))?;
    settings::create(&text)?;
    let is_first = note_try(TRIED)?;
    if !is_first || !our_devices()?.1.is_empty() {
        remove_devices()?;
        return Err(MonitorError::Unfinished);
    }
    let usual = Snapshot::take();
    create_device()?;
    // SAFETY: strings that outlive the call.
    let installed = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            None,
            &HSTRING::from(HARDWARE_ID),
            &HSTRING::from(inf.as_path()),
            INSTALLFLAG_FORCE,
            None,
        )
    };
    let done = installed
        .map_err(MonitorError::from)
        .and_then(|()| wait_until(START_LIMIT, layout::is_installed))
        .and_then(|()| settle(usual.ok().as_ref()));
    if done.is_ok() {
        forget_try(TRIED);
    } else {
        // Otherwise Windows would start it again with every start of this machine.
        let _ = remove_devices();
    }
    done
}

/// A registry key that Windows forgets when it restarts, also after a crash.
const TRIED: PCWSTR = w!(r"SOFTWARE\TetherDisplayDriverTried");

/// Notes a try. Returns whether it is the first one since Windows has started.
fn note_try(path: PCWSTR) -> Result<bool> {
    let mut key = HKEY::default();
    let mut found = REG_CREATE_KEY_DISPOSITION::default();
    // SAFETY: a static string and valid locals. The key is ours, and closed once.
    unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            path,
            None,
            None,
            REG_OPTION_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            Some(&mut found),
        )
        .ok()?;
        let _ = RegCloseKey(key);
    }
    Ok(found == REG_CREATED_NEW_KEY)
}

fn forget_try(path: PCWSTR) {
    // SAFETY: a static string. If this fails, the next installation asks for a restart first.
    let _ = unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, path) };
}

/// Waits until all displays are there, and takes them off the desktop. Windows usually extends it
/// onto new ones. Undoing that also saves the layout without them as the normal one.
fn settle(usual: Option<&Snapshot>) -> Result<()> {
    let wanted = settings::displays().unwrap_or(1) as usize;
    // If the driver has fewer, that is all right too.
    let _ = wait_until(COUNT_LIMIT, || layout::count() >= wanted);
    let _ = wait_until(EXTEND_LIMIT, layout::is_attached);
    if usual.is_some_and(|usual| usual.make_usual().is_ok()) {
        return Ok(());
    }
    crate::detach_all().map(|_| ())
}

/// Sets an installed driver up for several displays, and restarts it. Needs administrator rights.
/// Returns how many there are afterwards.
pub fn prepare() -> Result<usize> {
    if !layout::is_installed() {
        return Err(MonitorError::NotInstalled);
    }
    if layout::is_attached() {
        return Err(MonitorError::InUse);
    }
    let usual = Snapshot::take()?;
    let old = settings::prepare()?;
    match restart() {
        Ok(()) => {}
        // It reads the new settings then.
        Err(MonitorError::RestartWindows) => return Err(MonitorError::RestartWindows),
        Err(error) => {
            // It ran with the old settings, so it should do so again.
            settings::write(&old)?;
            let again = restart();
            let _ = settle(Some(&usual));
            return Err(again.err().unwrap_or(error));
        }
    }
    settle(Some(&usual))?;
    Ok(layout::count())
}

/// Removes the driver. The settings stay.
pub fn uninstall(folder: &Path) -> Result<()> {
    let inf = checked(folder)?;
    crate::detach_all()?;
    remove_devices()?;
    // SAFETY: a string that outlives the call.
    unsafe {
        DiUninstallDriverW(
            None,
            &HSTRING::from(inf.as_path()),
            DIUNINSTALLDRIVER_FLAGS(0),
            None,
        )
    }?;
    Ok(())
}

/// Closes the list when dropped.
struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: our own list, closed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn empty() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    }
}

fn create_device() -> Result<()> {
    // A list of strings, which ends with an empty one.
    let id: Vec<u8> = format!("{HARDWARE_ID}\0\0")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut device = empty();
    // SAFETY: the list is live, and the structure states its size.
    unsafe {
        let devices = Devices(SetupDiCreateDeviceInfoList(
            Some(&GUID_DEVCLASS_DISPLAY),
            None,
        )?);
        SetupDiCreateDeviceInfoW(
            devices.0,
            w!("MttVDD"),
            &GUID_DEVCLASS_DISPLAY,
            w!("Virtual Display Driver"),
            None,
            DICD_GENERATE_ID,
            Some(&mut device),
        )?;
        SetupDiSetDeviceRegistryPropertyW(devices.0, &mut device, SPDRP_HARDWAREID, Some(&id))?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, devices.0, Some(&device))?;
    }
    Ok(())
}

/// All of the driver's devices, also those that are not running.
fn our_devices() -> Result<(Devices, Vec<SP_DEVINFO_DATA>)> {
    let mut found = Vec::new();
    // SAFETY: the list is live, and the structure and buffer state their sizes.
    unsafe {
        let devices = Devices(SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_DISPLAY),
            PCWSTR::null(),
            None,
            SETUP_DI_GET_CLASS_DEVS_FLAGS(0),
        )?);
        for index in 0.. {
            let mut device = empty();
            if SetupDiEnumDeviceInfo(devices.0, index, &mut device).is_err() {
                break;
            }
            let mut id = [0u8; 512];
            let known = SetupDiGetDeviceRegistryPropertyW(
                devices.0,
                &device,
                SPDRP_HARDWAREID,
                None,
                Some(&mut id),
                None,
            );
            if known.is_ok() && is_ours(&id) {
                found.push(device);
            }
        }
        Ok((devices, found))
    }
}

/// Returns whether all of them went at once. Otherwise they go when Windows restarts.
fn remove_devices() -> Result<bool> {
    let (devices, found) = our_devices()?;
    let mut removed: Result<bool> = Ok(true);
    for device in &found {
        // SAFETY: the list is live, and the device is from it.
        let result = unsafe { SetupDiCallClassInstaller(DIF_REMOVE, devices.0, Some(device)) };
        let result = result
            .map_err(MonitorError::from)
            .map(|()| is_done(&devices, device).unwrap_or(true));
        // One that resists must not keep the others.
        removed = removed.and_then(|all| Ok(result? && all));
    }
    removed
}

/// Stops the driver and starts it again, so that it reads its settings. All its displays are
/// unplugged meanwhile.
fn restart() -> Result<()> {
    let (devices, found) = our_devices()?;
    let mut stopped: Result<bool> = Ok(true);
    for device in &found {
        stopped = stopped.and_then(|all| Ok(change(&devices, device, DICS_DISABLE)? && all));
    }
    let _ = wait_until(Duration::from_secs(5), || !layout::is_installed());
    // Whatever went wrong, it must not stay switched off.
    let mut started: Result<bool> = Ok(true);
    for device in &found {
        let result = change(&devices, device, DICS_ENABLE);
        let result = result.or_else(|_| change(&devices, device, DICS_ENABLE));
        started = started.and_then(|all| Ok(result? && all));
    }
    if !(stopped? && started?) {
        return Err(MonitorError::RestartWindows);
    }
    wait_until(START_LIMIT, layout::is_installed)
}

/// Switches a device on or off. Returns whether that happened at once.
fn change(devices: &Devices, device: &SP_DEVINFO_DATA, to: SETUP_DI_STATE_CHANGE) -> Result<bool> {
    let parameters = SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: to,
        Scope: DICS_FLAG_GLOBAL,
        HwProfile: 0,
    };
    // SAFETY: the list is live and the device is from it. The header is the first field of the
    // structure whose whole size is given.
    unsafe {
        SetupDiSetClassInstallParamsW(
            devices.0,
            Some(device),
            Some(&parameters.ClassInstallHeader),
            size_of::<SP_PROPCHANGE_PARAMS>() as u32,
        )?;
        SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, devices.0, Some(device))?;
    }
    is_done(devices, device)
}

/// Whether the last change to a device needs no restart of Windows.
fn is_done(devices: &Devices, device: &SP_DEVINFO_DATA) -> Result<bool> {
    let mut after = SP_DEVINSTALL_PARAMS_W {
        cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32,
        ..Default::default()
    };
    // SAFETY: the list is live and the device is from it. The structure states its size.
    unsafe { SetupDiGetDeviceInstallParamsW(devices.0, Some(device), &mut after) }?;
    let later = DI_NEEDREBOOT.0 | DI_NEEDRESTART.0;
    Ok(after.Flags.0 & later == 0)
}

/// Whether the first hardware id in a list is the driver's.
fn is_ours(ids: &[u8]) -> bool {
    let first: Vec<u16> = ids
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&first).eq_ignore_ascii_case(HARDWARE_ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_hardware_id_counts() {
        let id =
            |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        assert!(is_ours(&id("root\\mttvdd\0\0")));
        assert!(!is_ours(&id("PCI\\VEN_1002\0Root\\MttVDD\0\0")));
        assert!(!is_ours(&[0; 512]));
    }

    #[test]
    fn a_folder_without_the_driver_is_refused() {
        let result = checked(&std::env::temp_dir());
        assert!(matches!(result, Err(MonitorError::BadFile(_))));
    }

    /// Needs administrator rights, which the machine that builds the releases has.
    #[test]
    #[ignore = "writes to the registry of the whole machine"]
    fn a_try_counts_until_it_is_forgotten() {
        const TEST: PCWSTR = w!(r"SOFTWARE\TetherDisplayDriverTest");
        forget_try(TEST);
        assert!(note_try(TEST).unwrap());
        assert!(!note_try(TEST).unwrap());
        forget_try(TEST);
        assert!(note_try(TEST).unwrap());
        forget_try(TEST);
    }

    /// Only reads. There may be none on this machine.
    #[test]
    fn our_devices_can_be_listed() {
        let (_list, found) = our_devices().unwrap();
        assert!(!found.is_empty() || !layout::is_installed());
    }
}
