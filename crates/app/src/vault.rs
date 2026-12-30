//! The folder with the agent's keys, paired devices and settings.
//!
//! The agent runs before anyone signs in, so Windows cannot tie these files to a user. Anyone on
//! this machine could decrypt them, and only the folder's access list keeps them safe. Normal
//! users may create folders beside it, so one that is already there is not trusted before its
//! owner and its list have been checked.

use crate::rights::{self, PRIVATE_FOLDER};
use net::{Device, DeviceId, Store};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::FOLDERID_ProgramData;

const LOG: &str = "log.txt";
const OLD_LOG: &str = "log.old.txt";
/// The log starts again at this size, and one older part is kept.
const MAX_LOG: u64 = 256 << 10;
/// Everything that Tether puts there, apart from what a crash can leave behind.
const FILES: [&str; 7] = [
    "identity.bin",
    "devices.bin",
    "settings.txt",
    "wake.bin",
    "speaker.txt",
    LOG,
    OLD_LOG,
];

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error(
        "{0} can be read or changed by normal users, so Tether does not use it. Look at what is in it, delete it and try again"
    )]
    Unsafe(String),
    #[error("{0}: {1}")]
    Io(String, io::Error),
    #[error(transparent)]
    Windows(#[from] windows::core::Error),
    #[error(transparent)]
    Net(#[from] net::Error),
}

type Result<T> = std::result::Result<T, VaultError>;

pub fn folder() -> windows::core::Result<PathBuf> {
    Ok(rights::known_folder(&FOLDERID_ProgramData)?.join("Tether"))
}

/// Returns the folder if it is there and safe.
pub fn open() -> Result<PathBuf> {
    check(folder()?)
}

fn check(folder: PathBuf) -> Result<PathBuf> {
    let text = folder.display().to_string();
    match rights::is_private_folder(&folder) {
        Ok(true) => Ok(folder),
        Ok(false) => Err(VaultError::Unsafe(text)),
        Err(e) => Err(VaultError::Io(text, e)),
    }
}

/// Makes the folder, or checks the one that is there. Needs administrator rights.
pub fn create() -> Result<PathBuf> {
    let folder = folder()?;
    // Windows makes it with its access list in one step. If this fails because something of that
    // name exists, the check decides.
    let made = rights::create_folder(&folder, PRIVATE_FOLDER);
    if !folder.exists() {
        made?;
    }
    check(folder)
}

/// Deletes the agent's files. A folder that is not safe is left alone.
pub fn delete() -> Result<()> {
    let folder = folder()?;
    if !folder.exists() {
        return Ok(());
    }
    let folder = check(folder)?;
    let failed = |e| VaultError::Io(folder.display().to_string(), e);
    for file in std::fs::read_dir(&folder).map_err(failed)? {
        let file = file.map_err(failed)?;
        if is_ours(&file.file_name().to_string_lossy()) {
            std::fs::remove_file(file.path()).map_err(failed)?;
        }
    }
    std::fs::remove_dir(&folder).map_err(failed)
}

/// Nothing else is ever deleted.
fn is_ours(file: &str) -> bool {
    FILES.contains(&file) || file.ends_with(".tmp")
}

/// The devices of `all` that would be new to the agent. This device itself is never one of them:
/// every program of the user could then control the agent from this very machine.
pub fn new_devices(all: &[Device], known: &[Device], own: Option<DeviceId>) -> Vec<Device> {
    all.iter()
        .filter(|d| Some(d.id) != own && !known.iter().any(|k| k.id == d.id))
        .cloned()
        .collect()
}

/// Leaves only what shows as itself on one line, and not too much of it. Line breaks and signs
/// that turn the direction of text could otherwise hide or invent an entry.
fn plain(name: &str) -> String {
    let shows = |c: &char| c.is_alphanumeric() || (' '..='~').contains(c);
    name.chars().filter(shows).take(40).collect()
}

/// Names can be chosen by anyone, so the start of the id is shown as well.
pub fn describe(devices: &[Device]) -> String {
    devices
        .iter()
        .map(|d| format!("{}  (key {}...)\n", plain(&d.name), &d.id.to_string()[..8]))
        .collect()
}

pub fn store(folder: &Path) -> Store {
    Store::for_machine(folder)
}

/// All that is left of the log, oldest first.
pub fn read_log(folder: &Path) -> Option<String> {
    let parts = [OLD_LOG, LOG].map(|name| std::fs::read_to_string(folder.join(name)));
    let text: String = parts.into_iter().flatten().collect();
    (!text.is_empty()).then_some(text)
}

/// Notes what Tether does. Never what is typed, copied or shown.
pub fn log(folder: &Path, line: &str) {
    // Some lines contain a name from the network.
    let line = line.replace(char::is_control, " ");
    let path = folder.join(LOG);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = std::fs::rename(&path, folder.join(OLD_LOG));
    }
    // SAFETY: a plain call.
    let t = unsafe { GetLocalTime() };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    if let Ok(mut file) = file {
        let _ = writeln!(
            file,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}  {line}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_pretend_to_be_another_entry() {
        assert_eq!(plain("Jörg's PC (2)"), "Jörg's PC (2)");
        assert_eq!(
            plain("PC\r\n\nLaptop\u{202e}\u{2066}\u{200b}\u{2028}x"),
            "PCLaptopx"
        );
        assert_eq!(plain(&"a".repeat(5000)).len(), 40);
    }

    fn device(digit: char, name: &str) -> Device {
        Device {
            id: digit.to_string().repeat(64).parse().unwrap(),
            name: name.into(),
        }
    }

    #[test]
    fn only_new_devices_and_never_this_one() {
        let (pc, tablet, own) = (device('a', "PC"), device('b', "Tablet"), device('c', "PC"));
        let all = [pc.clone(), tablet.clone(), own.clone()];
        let known = [device('a', "Old name")];
        assert_eq!(new_devices(&all, &known, Some(own.id)), [tablet]);
        assert_eq!(new_devices(&all, &all, None), []);
        assert_eq!(describe(&[pc]), "PC  (key aaaaaaaa...)\n");
    }

    #[test]
    fn only_own_files_are_deleted() {
        for file in [
            "identity.bin",
            "devices.bin.123.tmp",
            "settings.tmp",
            "log.txt",
        ] {
            assert!(is_ours(file), "{file}");
        }
        assert!(!is_ours("letter.docx"));
    }

    #[test]
    fn a_folder_that_a_user_made_is_refused() {
        let folder = std::env::temp_dir().join(format!("tether-vault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(matches!(check(folder.clone()), Err(VaultError::Io(..))));
        std::fs::create_dir(&folder).unwrap();
        assert!(matches!(check(folder.clone()), Err(VaultError::Unsafe(_))));
        std::fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn the_log_does_not_grow_without_end() {
        let folder = std::env::temp_dir().join(format!("tether-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(LOG), vec![b'x'; MAX_LOG as usize + 1]).unwrap();
        log(&folder, "hello");
        let text = std::fs::read_to_string(folder.join(LOG)).unwrap();
        assert!(text.ends_with("  hello\n") && text.len() < 50, "{text}");
        assert!(folder.join("log.old.txt").exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
