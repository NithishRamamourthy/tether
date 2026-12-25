//! Puts the program's files in place, also over an older version that is running.
//!
//! Windows does not let anyone delete or overwrite a running program, but it can be renamed. So
//! everything new is first copied beside the old files. Then each old file makes room, and the
//! new one takes its name. Whatever goes wrong until the end can be undone.

use std::io;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::core::HSTRING;

/// All that belongs into the installed folder. Nothing else is copied from the kit, whatever may
/// lie beside it.
pub const KIT: [&str; 10] = [
    "tether.exe",
    "avcodec-63.dll",
    "avutil-61.dll",
    "swresample-7.dll",
    "FFmpeg-LICENSE.txt",
    r"driver\MttVDD.inf",
    r"driver\MttVDD.dll",
    r"driver\MttVDD.cat",
    r"driver\vdd_settings.xml",
    r"driver\LICENSE.txt",
];
const FOLDERS: [&str; 1] = ["driver"];

const NEW: &str = "tether-new";
const OLD: &str = "tether-old";

/// The first file of the kit that is not there.
pub fn missing(kit: &Path) -> Option<&'static str> {
    KIT.into_iter().find(|file| !kit.join(file).is_file())
}

fn with(path: &Path, more: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{more}"));
    name.into()
}

/// A name for an old file that is not taken. An earlier one may still be in use.
fn retired(path: &Path) -> PathBuf {
    let mut number = 0;
    loop {
        let name = with(path, &format!("{number}.{OLD}"));
        if !name.exists() {
            return name;
        }
        number += 1;
    }
}

#[derive(Debug, Default)]
pub struct Replaced {
    /// The new files, and what each of them replaced.
    done: Vec<(PathBuf, Option<PathBuf>)>,
    folders: Vec<PathBuf>,
}

/// Copies the kit. If it fails, everything is as before.
pub fn copy(kit: &Path, to: &Path) -> io::Result<Replaced> {
    let mut replaced = Replaced::default();
    match replaced.copy(kit, to) {
        Ok(()) => Ok(replaced),
        Err(error) => {
            for file in KIT {
                let _ = std::fs::remove_file(with(&to.join(file), NEW));
            }
            replaced.undo();
            Err(error)
        }
    }
}

impl Replaced {
    fn copy(&mut self, kit: &Path, to: &Path) -> io::Result<()> {
        for folder in std::iter::once(to.to_path_buf()).chain(FOLDERS.map(|f| to.join(f))) {
            if !folder.is_dir() {
                std::fs::create_dir(&folder)?;
                self.folders.push(folder);
            }
        }
        for file in KIT {
            std::fs::copy(kit.join(file), with(&to.join(file), NEW))?;
        }
        for file in KIT {
            let target = to.join(file);
            let old = if target.exists() {
                let old = retired(&target);
                std::fs::rename(&target, &old)?;
                Some(old)
            } else {
                None
            };
            self.done.push((target.clone(), old));
            std::fs::rename(with(&target, NEW), &target)?;
        }
        Ok(())
    }

    /// Brings the old files back.
    pub fn undo(self) {
        for (target, old) in self.done.into_iter().rev() {
            if target.exists() && std::fs::remove_file(&target).is_err() {
                // It runs already.
                let _ = std::fs::rename(&target, retired(&target));
            }
            if let Some(old) = old {
                let _ = std::fs::rename(old, target);
            }
        }
        for folder in self.folders.into_iter().rev() {
            // Fails if something is left in it, which is right.
            let _ = std::fs::remove_dir(folder);
        }
    }
}

/// Deletes old files that are no longer in use. The others get another chance next time.
pub fn tidy(folder: &Path) {
    for folder in std::iter::once(folder.to_path_buf()).chain(FOLDERS.map(|f| folder.join(f))) {
        for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if is_leftover(&file.file_name().to_string_lossy()) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

fn is_leftover(name: &str) -> bool {
    name.ends_with(&format!(".{OLD}")) || name.ends_with(&format!(".{NEW}"))
}

/// Deletes the installed files, and nothing that is not ours. Returns those in use, which
/// `later` has to take care of.
pub fn delete(folder: &Path) -> Vec<PathBuf> {
    for file in KIT {
        let path = folder.join(file);
        if path.exists() && std::fs::remove_file(&path).is_err() {
            // At least the name becomes free for a new installation.
            let _ = std::fs::rename(&path, retired(&path));
        }
    }
    tidy(folder);
    let mut left = Vec::new();
    for folder in FOLDERS
        .map(|f| folder.join(f))
        .into_iter()
        .chain([folder.to_path_buf()])
    {
        if !folder.exists() || std::fs::remove_dir(&folder).is_ok() {
            continue;
        }
        let files = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        left.extend(
            files
                .filter(|f| is_leftover(&f.file_name().to_string_lossy()))
                .map(|f| f.path()),
        );
        left.push(folder);
    }
    left
}

/// Lets Windows delete something at its next start. A folder stays if it is not empty by then.
pub fn delete_later(path: &Path) -> windows::core::Result<()> {
    // SAFETY: a string that outlives the call.
    unsafe { MoveFileExW(&HSTRING::from(path), None, MOVEFILE_DELAY_UNTIL_REBOOT) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, read_to_string};
    use std::os::windows::fs::OpenOptionsExt;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An empty folder with a kit of `version` in it.
    fn prepare(name: &str) -> Folder {
        let folder =
            std::env::temp_dir().join(format!("tether-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        Folder(folder)
    }

    fn kit(folder: &Folder, version: &str) -> PathBuf {
        let kit = folder.0.join(version);
        std::fs::create_dir_all(kit.join("driver")).unwrap();
        for file in KIT {
            std::fs::write(kit.join(file), version).unwrap();
        }
        kit
    }

    fn assert_version(folder: &Path, version: &str) {
        for file in KIT {
            assert_eq!(
                read_to_string(folder.join(file)).unwrap(),
                version,
                "{file}"
            );
        }
    }

    /// Opens a file the way that Windows keeps a running program: it can be renamed, but
    /// neither written nor deleted.
    fn hold(path: &Path) -> File {
        const SHARE_READ_AND_DELETE: u32 = 1 | 4;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ_AND_DELETE)
            .open(path)
            .unwrap()
    }

    #[test]
    fn a_new_installation_and_an_update_and_a_removal() {
        let folder = prepare("life");
        let to = folder.0.join("installed");
        let one = kit(&folder, "one");
        // Something that was slipped into the kit does not get in.
        std::fs::write(one.join("version.dll"), "evil").unwrap();
        copy(&one, &to).unwrap();
        assert_version(&to, "one");
        assert!(!to.join("version.dll").exists());

        let running = hold(&to.join("tether.exe"));
        copy(&kit(&folder, "two"), &to).unwrap();
        assert_version(&to, "two");
        drop(running);
        tidy(&to);
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), KIT.len() - 5 + 1);

        assert!(delete(&to).is_empty());
        assert!(!to.exists());
    }

    #[test]
    fn a_failed_update_leaves_the_old_version() {
        let folder = prepare("failed");
        let to = folder.0.join("installed");
        copy(&kit(&folder, "one"), &to).unwrap();
        let two = kit(&folder, "two");
        std::fs::remove_file(two.join(KIT[9])).unwrap();
        assert_eq!(missing(&two), Some(KIT[9]));
        assert!(copy(&two, &to).is_err());
        assert_version(&to, "one");
        assert!(missing(&to).is_none());

        // Also when it fails later than here.
        copy(&kit(&folder, "three"), &to).unwrap().undo();
        assert_version(&to, "one");
        tidy(&to);
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), KIT.len() - 5 + 1);
    }

    #[test]
    fn a_failed_first_installation_leaves_nothing() {
        let folder = prepare("nothing");
        let to = folder.0.join("installed");
        assert!(copy(&folder.0.join("no kit"), &to).is_err());
        assert!(!to.exists());
        copy(&kit(&folder, "one"), &to).unwrap().undo();
        assert!(!to.exists());
    }

    #[test]
    fn a_removal_spares_what_is_not_ours() {
        let folder = prepare("spares");
        let to = folder.0.join("installed");
        copy(&kit(&folder, "one"), &to).unwrap();
        std::fs::write(to.join("notes.txt"), "mine").unwrap();
        assert_eq!(delete(&to), std::slice::from_ref(&to));
        assert_eq!(read_to_string(to.join("notes.txt")).unwrap(), "mine");
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1);
    }
}
