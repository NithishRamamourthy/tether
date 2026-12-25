//! Installs and removes Virtual Display Driver. Both need administrator rights.

use crate::layout::{self, wait_until};
use crate::{Mode, MonitorError, Result, settings};
use std::io::{Read, Write};
use std::mem::size_of;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Storage::FileSystem::SECURITY_ANONYMOUS;
use windows::core::{HSTRING, PCWSTR, w};

const HARDWARE_ID: &str = r"Root\MttVDD";
const PIPE: &str = r"\\.\pipe\MTTVirtualDisplayPipe";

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

/// Installs the driver from `folder`, set up to offer `mode`. The display is not used yet.
pub fn install(folder: &Path, mode: Mode) -> Result<()> {
    if layout::is_installed() {
        return Ok(());
    }
    let inf = checked(folder)?;
    let original = String::from_utf8_lossy(&read(&folder.join("vdd_settings.xml"))?).into_owned();
    settings::create(&original, mode)?;
    // One that is there but not running would be in the way.
    remove_devices()?;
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
    if let Err(error) = installed {
        let _ = remove_devices();
        return Err(error.into());
    }
    wait_until(Duration::from_secs(20), layout::is_installed)?;
    // Windows usually extends the desktop onto a new display. Undoing that also saves the
    // layout without it as the normal one.
    if wait_until(Duration::from_secs(5), layout::is_attached).is_ok() {
        layout::detach()?;
    }
    Ok(())
}

/// Removes the driver. The settings stay.
pub fn uninstall(folder: &Path) -> Result<()> {
    let inf = checked(folder)?;
    layout::detach()?;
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

/// Makes the driver read its settings again.
pub fn reload() -> Result<()> {
    let failed = |e| MonitorError::File(PIPE.into(), e);
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        // Whoever owns the pipe must not act in our name.
        .security_qos_flags(SECURITY_ANONYMOUS.0)
        .open(PIPE)
        .map_err(failed)?;
    let command: Vec<u8> = "RELOAD_DRIVER\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    pipe.write_all(&command).map_err(failed)?;
    // It answers with log lines, or closes the pipe.
    let _ = pipe.read(&mut [0; 1024]);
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

/// Removes the driver's devices, also those that are not running.
fn remove_devices() -> Result<()> {
    // SAFETY: the list is live, and the structure and buffer state their sizes.
    unsafe {
        let devices = Devices(SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_DISPLAY),
            PCWSTR::null(),
            None,
            SETUP_DI_GET_CLASS_DEVS_FLAGS(0),
        )?);
        let mut found = Vec::new();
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
        for device in found {
            SetupDiCallClassInstaller(DIF_REMOVE, devices.0, Some(&device))?;
        }
    }
    Ok(())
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
}
