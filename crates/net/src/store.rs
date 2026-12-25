//! The identity and the paired devices, encrypted for the current Windows user, or for this
//! machine if a Windows service has to read them before anyone signs in.

use crate::identity::{Identity, clean_name};
use crate::{Device, DeviceId, Error, Result};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    CryptUnprotectData,
};
use windows::core::PCWSTR;

/// Reads the files on every use, because the UI, host and viewer are separate processes.
pub struct Store {
    folder: PathBuf,
    whole_machine: bool,
    pub(crate) writing: Mutex<()>,
}

impl Store {
    pub fn open(folder: impl Into<PathBuf>) -> Result<Self> {
        let folder = folder.into();
        std::fs::create_dir_all(&folder)?;
        Ok(Self::existing(folder))
    }

    /// Changes nothing on disk before something is written.
    pub fn existing(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            whole_machine: false,
            writing: Mutex::new(()),
        }
    }

    /// Any user of this machine can decrypt these files, so only the folder protects them. The
    /// caller must have made sure that nobody but administrators can read or change it.
    pub fn for_machine(protected: impl Into<PathBuf>) -> Self {
        Self {
            whole_machine: true,
            ..Self::existing(protected)
        }
    }

    /// The id of this device. Makes an identity on first use.
    pub fn own_id(&self) -> Result<DeviceId> {
        Ok(self.identity()?.id())
    }

    /// The id of this device, if it has one already.
    pub fn id(&self) -> Result<Option<DeviceId>> {
        Ok(self.saved_identity()?.map(|identity| identity.id()))
    }

    /// Becomes the same device as `other`, and also trusts `devices`. If this store belonged to
    /// another identity, its devices know only that one, so they are forgotten.
    ///
    /// Only reads from `other`, because this may run with more rights than its owner has.
    pub fn take_over(&self, other: &Store, devices: &[Device]) -> Result<()> {
        let identity = other.saved_identity()?.ok_or(Error::Damaged("identity"))?;
        if self.id().ok().flatten() != Some(identity.id()) {
            // The devices go first. A crash in between must not leave them with a new identity.
            let _guard = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
            self.write("devices.bin", b"")?;
            self.write("identity.bin", &identity.to_bytes())?;
        }
        devices.iter().try_for_each(|d| self.trust(d.clone()))
    }

    /// Trusts a device without a PIN. Only for one that a store of the same user trusts already.
    pub fn trust(&self, device: Device) -> Result<()> {
        self.add(Device {
            name: clean_name(&device.name),
            ..device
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
        if let Some(identity) = self.saved_identity()? {
            return Ok(identity);
        }
        let identity = Identity::generate()?;
        self.write("identity.bin", &identity.to_bytes())?;
        Ok(identity)
    }

    fn saved_identity(&self) -> Result<Option<Identity>> {
        let Some(bytes) = self.read("identity.bin", "identity")? else {
            return Ok(None);
        };
        let identity = Identity::from_bytes(&bytes).ok_or(Error::Damaged("identity"))?;
        Ok(Some(identity))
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
        std::fs::write(&temporary, protect(bytes, self.whole_machine)?)?;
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

fn protect(bytes: &[u8], whole_machine: bool) -> Result<Vec<u8>> {
    let mut flags = CRYPTPROTECT_UI_FORBIDDEN;
    if whole_machine {
        flags |= CRYPTPROTECT_LOCAL_MACHINE;
    }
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
            flags,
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
    fn a_machine_store_takes_over_identity_and_devices() {
        let (user, folder) = (store("user"), store("machine").folder);
        let machine = Store::for_machine(&folder);
        assert_eq!(machine.id().unwrap(), None);
        let (a, b) = (device("PC"), device("Tablet"));
        assert!(machine.take_over(&user, &[]).is_err());
        assert_eq!(user.id().unwrap(), None);
        user.own_id().unwrap();
        user.add(a.clone()).unwrap();
        machine.take_over(&user, std::slice::from_ref(&a)).unwrap();
        assert_eq!(machine.id().unwrap(), user.id().unwrap());
        assert_eq!(machine.devices().unwrap(), std::slice::from_ref(&a));

        // More devices of the same user are added, and what was paired since then stays.
        machine.add(b.clone()).unwrap();
        machine.take_over(&user, &[]).unwrap();
        assert_eq!(machine.devices().unwrap(), [a, b]);

        // With another identity, the old devices would never get in anyway.
        let other = store("other-user");
        other.own_id().unwrap();
        machine.take_over(&other, &[]).unwrap();
        assert_eq!(machine.id().unwrap(), other.id().unwrap());
        assert_eq!(machine.devices().unwrap(), []);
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
