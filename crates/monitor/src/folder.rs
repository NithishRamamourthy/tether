//! A folder that anyone on this computer may change, used with more rights than they have.
//!
//! Somebody could put a link in the place of the folder or of a file in it, and have us write or
//! read elsewhere. So the folder itself is held open, which keeps everyone from replacing it, and
//! neither it nor a file that we read may be a link.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileInformationByHandle,
};

/// Far more than any settings of the driver take.
const MAX_LEN: u64 = 4 << 20;

pub struct Folder {
    path: PathBuf,
    /// While it is open, nobody can rename or delete the folder.
    _held: File,
}

fn refused(what: &str) -> Error {
    Error::new(ErrorKind::PermissionDenied, format!("it is {what}"))
}

fn is_link(file: &File) -> Result<bool> {
    let attributes = file.metadata()?.file_attributes();
    Ok(attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
}

fn names_of(file: &File) -> Result<u32> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for as long as `file`, and the structure is a valid local.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information) }?;
    Ok(information.nNumberOfLinks)
}

impl Folder {
    pub fn open(path: &Path) -> Result<Self> {
        // Windows holds others back only for a handle that may also list the folder.
        let held = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY.0 | FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        if is_link(&held)? {
            return Err(refused("a link to another folder"));
        }
        if !held.metadata()?.is_dir() {
            return Err(refused("no folder"));
        }
        Ok(Self {
            path: path.into(),
            _held: held,
        })
    }

    pub fn has(&self, name: &str) -> bool {
        self.path.join(name).symlink_metadata().is_ok()
    }

    /// Reads a file that is really in this folder: what we read may end up in a copy beside it,
    /// which everyone can read.
    pub fn read(&self, name: &str) -> Result<String> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(self.path.join(name))?;
        if is_link(&file)? || names_of(&file)? > 1 {
            return Err(refused("a link to another file"));
        }
        let mut text = String::new();
        if file.take(MAX_LEN + 1).read_to_string(&mut text)? as u64 > MAX_LEN {
            return Err(Error::new(ErrorKind::InvalidData, "it is too long"));
        }
        Ok(text)
    }

    /// Nobody may ever read half a file. A link in its place is replaced, and not followed.
    pub fn replace(&self, name: &str, text: &str) -> Result<()> {
        let temporary = self.path.join(format!("{name}.tether.tmp"));
        let _ = std::fs::remove_file(&temporary);
        File::create_new(&temporary)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| std::fs::rename(&temporary, self.path.join(name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn empty(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tether-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_file_is_replaced_whole() {
        let path = empty("folder");
        let folder = Folder::open(&path).unwrap();
        assert!(!folder.has("a.xml") && folder.read("a.xml").is_err());
        for text in ["a much longer first text", "short"] {
            folder.replace("a.xml", text).unwrap();
            assert_eq!(folder.read("a.xml").unwrap(), text);
        }
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
        drop(folder);
        std::fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn links_are_refused_and_the_folder_stays_where_it_is() {
        let path = empty("links");
        let (real, link) = (path.join("real"), path.join("link"));
        std::fs::create_dir(&real).unwrap();
        // Unlike other links, everyone may make a junction.
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &real])
            .output()
            .unwrap();
        assert!(made.status.success());
        assert!(Folder::open(&link).is_err());

        let secret = path.join("secret.txt");
        std::fs::write(&secret, "secret").unwrap();
        std::fs::hard_link(&secret, real.join("a.xml")).unwrap();
        let folder = Folder::open(&real).unwrap();
        assert!(folder.read("a.xml").is_err());
        folder.replace("a.xml", "ours").unwrap();
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "secret");
        assert!(std::fs::rename(&real, path.join("away")).is_err());
        drop(folder);
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&path).unwrap();
    }
}
