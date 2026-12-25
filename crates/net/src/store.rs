//! The identity and the paired devices, encrypted for the current Windows user.

use crate::identity::{Identity, clean_name};
use crate::{Device, DeviceId, Error, Result};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

/// Reads the files on every use, because the UI, host and viewer are separate processes.
pub struct Store {
    folder: PathBuf,
    pub(crate) writing: Mutex<()>,
}

impl Store {
    pub fn open(folder: impl Into<PathBuf>) -> Result<Self> {
        let folder = folder.into();
        std::fs::create_dir_all(&folder)?;
        Ok(Self {
            folder,
            writing: Mutex::new(()),
        })
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        const DAMAGED: Error = Error::Damaged("device list");
        let Some(bytes) = self.read("devices.bin", "device list")? else {
            return Ok(Vec::new());
        };
        let text = String::from_utf8(bytes).map_err(|_| DAMAGED)?;
        text.lines()
            .map(|line| {
                let (id, name) = line.split_once(' ').ok_or(DAMAGED)?;
                Ok(Device {
                    id: id.parse().map_err(|_| DAMAGED)?,
                    name: clean_name(name),
                })
            })
            .collect()
    }

    pub fn find(&self, id: DeviceId) -> Result<Option<Device>> {
        Ok(self.devices()?.into_iter().find(|d| d.id == id))
    }

    /// Stops trusting a device.
    pub fn remove(&self, id: DeviceId) -> Result<()> {
        self.change(|devices| devices.retain(|d| d.id != id))?;
        self.forget_sleeper(id)
    }

    pub(crate) fn add(&self, device: Device) -> Result<()> {
        self.change(|devices| {
            devices.retain(|d| d.id != device.id);
            devices.push(device);
        })
    }

    fn change(&self, edit: impl FnOnce(&mut Vec<Device>)) -> Result<()> {
        let _guard = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut devices = self.devices()?;
        edit(&mut devices);
        // Names hold no line breaks, because `clean_name` made them.
        let text: String = devices
            .iter()
            .map(|d| format!("{} {}\n", d.id, d.name))
            .collect();
        self.write("devices.bin", text.as_bytes())
    }

    /// Loads the identity, or makes one on first use. A damaged file is an error, because a new
    /// identity would silently break every existing pairing.
    pub(crate) fn identity(&self) -> Result<Identity> {
        let _guard = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(bytes) = self.read("identity.bin", "identity")? {
            return Identity::from_bytes(&bytes).ok_or(Error::Damaged("identity"));
        }
        let identity = Identity::generate()?;
        self.write("identity.bin", &identity.to_bytes())?;
        Ok(identity)
    }

    pub(crate) fn read(&self, file: &str, what: &'static str) -> Result<Option<Vec<u8>>> {
        match std::fs::read(self.folder.join(file)) {
            Ok(bytes) => unprotect(&bytes)
                .map(Some)
                .map_err(|_| Error::Damaged(what)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Replaces the file in one step, so a crash leaves the old or the new one.
    pub(crate) fn write(&self, file: &str, bytes: &[u8]) -> Result<()> {
        let temporary = self
            .folder
            .join(format!("{file}.{}.tmp", std::process::id()));
        std::fs::write(&temporary, protect(bytes)?)?;
        std::fs::rename(&temporary, self.folder.join(file))?;
        Ok(())
    }
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

/// Copies and frees a buffer that Windows allocated.
fn take(output: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    // SAFETY: on success DPAPI returns `cbData` readable bytes, allocated with LocalAlloc and
    // now ours to free, once.
    unsafe {
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        bytes
    }
}

fn protect(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input blob describes a live slice that Windows only reads, and the output is a
    // valid local.
    unsafe {
        CryptProtectData(
            &blob(bytes),
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    Ok(take(output))
}

fn unprotect(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`.
    unsafe {
        CryptUnprotectData(
            &blob(bytes),
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    Ok(take(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> Store {
        let folder =
            std::env::temp_dir().join(format!("tether-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        Store::open(folder).unwrap()
    }

    fn device(name: &str) -> Device {
        Device {
            id: Identity::generate().unwrap().id(),
            name: name.into(),
        }
    }

    #[test]
    fn devices_are_added_replaced_and_removed() {
        let store = store("devices");
        assert_eq!(store.devices().unwrap(), []);
        let (a, b) = (device("PC"), device("Laptop é"));
        store.add(a.clone()).unwrap();
        store.add(b.clone()).unwrap();
        let renamed = Device {
            name: "Desk".into(),
            ..a.clone()
        };
        store.add(renamed.clone()).unwrap();
        assert_eq!(store.devices().unwrap(), [b.clone(), renamed]);
        store.remove(a.id).unwrap();
        assert_eq!(store.find(a.id).unwrap(), None);
        assert_eq!(store.find(b.id).unwrap(), Some(b));
    }

    #[test]
    fn identity_is_kept_and_encrypted() {
        let store = store("identity");
        let identity = store.identity().unwrap();
        assert_eq!(store.identity().unwrap().id(), identity.id());
        let file = std::fs::read(store.folder.join("identity.bin")).unwrap();
        let key = identity.key.secret_pkcs8_der();
        assert!(!file.windows(16).any(|w| w == &key[key.len() - 16..]));
    }

    #[test]
    fn damaged_files_are_errors_not_fresh_starts() {
        let store = store("damaged");
        store.identity().unwrap();
        store.add(device("PC")).unwrap();
        for file in ["identity.bin", "devices.bin"] {
            let path = store.folder.join(file);
            let mut bytes = std::fs::read(&path).unwrap();
            let middle = bytes.len() / 2;
            bytes[middle] ^= 1;
            std::fs::write(&path, bytes).unwrap();
        }
        assert!(matches!(store.identity(), Err(Error::Damaged(_))));
        assert!(matches!(store.devices(), Err(Error::Damaged(_))));
        assert!(store.add(device("other")).is_err());
    }
}
