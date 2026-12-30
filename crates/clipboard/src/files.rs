//! The files and folders that were copied on this machine.

use crate::wire::{Entry, MAX_ENTRIES};
use crate::{Error, Result, names};
use std::collections::HashSet;
use std::fs::{self, File, Metadata};
use std::io::{Seek, SeekFrom};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_SEQUENTIAL_SCAN, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW,
};

/// Whoever pastes is waiting for the list.
const WALK_LIMIT: Duration = Duration::from_secs(25);

/// Everything that a paste brings over, as it was at one moment.
pub struct Listing {
    pub number: u32,
    pub entries: Vec<Entry>,
    /// Where each entry really is.
    places: Vec<PathBuf>,
    /// The files that have arrived whole.
    arrived: Mutex<HashSet<u32>>,
    /// Whether links were left out.
    has_links: bool,
}

impl Listing {
    /// Walks through the copied files and folders. Links and junctions are left out, since they
    /// could lead anywhere. Anything else that cannot be copied is an error, because a copy that
    /// silently misses something is worse than none.
    pub fn make(number: u32, copied: &[PathBuf]) -> Result<Self> {
        let mut listing = Self {
            number,
            entries: Vec::new(),
            places: Vec::new(),
            arrived: Mutex::default(),
            has_links: false,
        };
        let end = Instant::now() + WALK_LIMIT;
        let mut taken = HashSet::new();
        for path in copied {
            if is_link(&fs::symlink_metadata(path)?) {
                listing.has_links = true;
                continue;
            }
            // The path up to here may well contain links, which the user has followed.
            let real = fs::canonicalize(path)?;
            let name = real.file_name().and_then(|n| n.to_str());
            let name = free_name(name.ok_or(Error::Failed)?, &mut taken);
            listing.add(name, real, end)?;
        }
        if listing.entries.is_empty() {
            return Err(Error::Failed);
        }
        Ok(listing)
    }

    fn add(&mut self, name: String, place: PathBuf, end: Instant) -> Result<()> {
        // Not a recursion, so that deep folders cannot exhaust the stack.
        let mut waiting = vec![(name, place)];
        while let Some((path, place)) = waiting.pop() {
            let meta = fs::symlink_metadata(&place)?;
            if is_link(&meta) {
                self.has_links = true;
                continue;
            }
            if self.entries.len() >= MAX_ENTRIES || Instant::now() > end {
                return Err(Error::TooBig);
            }
            if !names::is_safe(&path) {
                return Err(Error::Failed);
            }
            if meta.is_dir() {
                for child in fs::read_dir(&place)? {
                    let child = child?;
                    let name = child.file_name();
                    let name = name.to_str().ok_or(Error::Failed)?;
                    waiting.push((format!("{path}\\{name}"), child.path()));
                }
            }
            self.entries.push(Entry {
                path,
                folder: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.file_size() },
                modified: meta.last_write_time(),
            });
            self.places.push(place);
        }
        Ok(())
    }

    /// Notes that a file has arrived. Returns whether it was the last one. Empty files do not count,
    /// because nobody asks for them.
    pub fn is_last(&self, index: u32) -> bool {
        let mut arrived = self.arrived.lock().unwrap_or_else(PoisonError::into_inner);
        let is_new = arrived.insert(index);
        let all = self.entries.iter().filter(|entry| entry.size > 0);
        is_new && arrived.len() == all.count()
    }

    /// Whether this listing still has everything that is there, so that nothing is lost with the
    /// originals.
    pub fn is_whole(&self, copied: &[PathBuf]) -> bool {
        !self.has_links && Self::make(0, copied).is_ok_and(|now| now.entries == self.entries)
    }

    /// Opens a file of this listing, and fails if it is no longer the one that was listed.
    pub fn open(&self, index: u32, offset: u64) -> Result<(File, u64)> {
        let index = index as usize;
        let (entry, place) = self
            .entries
            .get(index)
            .zip(self.places.get(index))
            .ok_or(Error::Gone)?;
        if entry.folder || offset > entry.size {
            return Err(Error::Protocol);
        }
        let mut file = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN.0)
            .open(place)?;
        let meta = file.metadata()?;
        let same = !meta.is_dir()
            && meta.file_size() == entry.size
            && meta.last_write_time() == entry.modified
            // Someone may have put a link in the way since.
            && final_path(&file)? == *place;
        if !same {
            return Err(Error::Failed);
        }
        file.seek(SeekFrom::Start(offset))?;
        Ok((file, entry.size - offset))
    }
}

/// True for links and junctions, but not for files that OneDrive keeps in the cloud.
fn is_link(meta: &Metadata) -> bool {
    meta.is_symlink()
}

/// Files from different folders can have the same name, for example in search results.
fn free_name(name: &str, taken: &mut HashSet<String>) -> String {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let extension = path.extension().and_then(|e| e.to_str());
    let mut free = name.to_string();
    let mut number = 2;
    while !taken.insert(free.to_lowercase()) {
        free = match extension {
            Some(extension) => format!("{stem} ({number}).{extension}"),
            None => format!("{stem} ({number})"),
        };
        number += 1;
    }
    free
}

fn final_path(file: &File) -> Result<PathBuf> {
    // The longest that Windows allows.
    let mut buffer = vec![0; 32_768];
    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(0);
    // SAFETY: the file is open and the buffer is valid.
    let len =
        unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buffer, flags) };
    match buffer.get(..len as usize) {
        Some(path) if len > 0 => Ok(std::ffi::OsString::from_wide(path).into()),
        _ => Err(std::io::Error::last_os_error().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Folder;
    use std::io::Read;
    use std::process::Command;

    fn junction(link: &Path, target: &Path) {
        // Unlike symbolic links, they need no special rights.
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, target])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    fn paths(listing: &Listing) -> Vec<&str> {
        let mut all: Vec<_> = listing.entries.iter().map(|e| e.path.as_str()).collect();
        all.sort_unstable();
        all
    }

    #[test]
    fn folders_are_walked_and_links_are_not_followed() {
        let folder = Folder::new();
        folder.write("secret\\key", b"private");
        folder.write("top\\a.txt", b"one");
        folder.write("top\\sub\\ü.txt", b"three");
        fs::create_dir(folder.0.join("top\\empty")).unwrap();
        junction(&folder.0.join("top\\way out"), &folder.0.join("secret"));
        junction(&folder.0.join("top\\loop"), &folder.0.join("top"));
        junction(&folder.0.join("outside"), &folder.0.join("secret"));

        let copied = [folder.0.join("top"), folder.0.join("outside")];
        let listing = Listing::make(1, &copied).unwrap();
        let expected = [
            "top",
            "top\\a.txt",
            "top\\empty",
            "top\\sub",
            "top\\sub\\ü.txt",
        ];
        assert_eq!(paths(&listing), expected);
        let size = |path| {
            listing
                .entries
                .iter()
                .find(|e| e.path == path)
                .unwrap()
                .size
        };
        assert_eq!((size("top\\a.txt"), size("top\\empty")), (3, 0));
        // The other side accepts what we send.
        let bytes = crate::wire::encode_listing(1, &listing.entries).unwrap();
        assert_eq!(
            crate::wire::parse_listing(&bytes).unwrap().1,
            listing.entries
        );
        // Nothing but a link.
        assert!(Listing::make(1, &copied[1..]).is_err());
    }

    #[test]
    fn only_listed_and_unchanged_files_are_opened() {
        let folder = Folder::new();
        folder.write("top\\sub\\a", b"harmless");
        folder.write("secret\\a", b"harmless");
        let listing = Listing::make(1, &[folder.0.join("top")]).unwrap();
        let place = |path| {
            let mut entries = listing.entries.iter();
            entries.position(|e| e.path == path).unwrap() as u32
        };
        let file = place("top\\sub\\a");
        let mut text = String::new();
        let (mut open, size) = listing.open(file, 4).unwrap();
        open.read_to_string(&mut text).unwrap();
        assert_eq!((text.as_str(), size), ("less", 4));
        drop(open);
        assert!(listing.open(file, 9).is_err());
        assert!(listing.open(place("top\\sub"), 0).is_err());
        assert!(matches!(listing.open(3, 0), Err(Error::Gone)));

        // A link takes the folder's place. Even an identical file behind it is refused.
        let modified = fs::metadata(folder.0.join("top\\sub\\a")).unwrap();
        let modified = modified.modified().unwrap();
        let secret = File::options().write(true).open(folder.0.join("secret\\a"));
        secret.unwrap().set_modified(modified).unwrap();
        fs::rename(folder.0.join("top\\sub"), folder.0.join("moved")).unwrap();
        junction(&folder.0.join("top\\sub"), &folder.0.join("secret"));
        assert!(matches!(listing.open(file, 0), Err(Error::Failed)));

        fs::remove_dir(folder.0.join("top\\sub")).unwrap();
        fs::rename(folder.0.join("moved"), folder.0.join("top\\sub")).unwrap();
        assert!(listing.open(file, 0).is_ok());
        folder.write("top\\sub\\a", b"harmful!");
        // Windows' clock for files is so coarse that all of this can happen in one moment.
        let changed = File::options()
            .write(true)
            .open(folder.0.join("top\\sub\\a"));
        let later = modified + Duration::from_secs(1);
        changed.unwrap().set_modified(later).unwrap();
        assert!(listing.open(file, 0).is_err(), "it was changed");
    }

    #[test]
    fn equal_names_are_told_apart() {
        let folder = Folder::new();
        let copied = ["1", "2", "3"].map(|n| folder.write(&format!("{n}\\a.txt"), b""));
        let listing = Listing::make(1, &copied).unwrap();
        assert_eq!(paths(&listing), ["a (2).txt", "a (3).txt", "a.txt"]);
    }

    #[test]
    fn paths_that_explorer_cannot_take_are_an_error() {
        let folder = Folder::new();
        let deep = format!("top\\{0}\\{0}\\{0}", "d".repeat(90));
        fs::create_dir_all(Path::new(r"\\?\").join(folder.0.join(deep))).unwrap();
        assert!(Listing::make(1, &[folder.0.join("top")]).is_err());
    }

    #[test]
    fn a_cut_folder_with_something_new_is_not_whole() {
        let folder = Folder::new();
        folder.write("top\\a.txt", b"a");
        let cut = [folder.0.join("top")];
        let listing = Listing::make(1, &cut).unwrap();
        assert!(listing.is_whole(&cut));
        folder.write("top\\new.txt", b"b");
        assert!(!listing.is_whole(&cut));
    }
}
