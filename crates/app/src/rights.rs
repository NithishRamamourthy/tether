//! Who may do what: security descriptors, owners, and what this process itself is allowed.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT, SE_KERNEL_OBJECT, SE_OBJECT_TYPE,
};
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{GUID, HSTRING, PWSTR};

pub const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// Everything that changes an object or lets someone change it later: write, append, delete,
/// attributes, permissions, owner, and the generic forms.
const CHANGE: u32 = 0x0002
    | 0x0004
    | 0x0010
    | 0x0040
    | 0x0100
    | 0x0001_0000
    | 0x0004_0000
    | 0x0008_0000
    | 0x1000_0000
    | 0x4000_0000;

/// A folder that only the system and administrators can read or change. `P` keeps the entries of
/// the folder above out, and `OICI` hands these down to everything inside.
pub const PRIVATE_FOLDER: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// A security descriptor made from its text form.
pub struct Descriptor(PSECURITY_DESCRIPTOR);

// SAFETY: it owns its memory, which nobody changes.
unsafe impl Send for Descriptor {}
// SAFETY: as above.
unsafe impl Sync for Descriptor {}

impl Descriptor {
    pub fn new(text: &str) -> windows::core::Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a string that outlives the call, and a valid local.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(text),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
        }
        Ok(Self(descriptor))
    }

    /// Valid as long as `self`.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: Windows allocated it with LocalAlloc, and it is freed once.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// One entry of an access list.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    allows: bool,
    /// Only applies to what is created inside.
    inherit_only: bool,
    rights: u32,
    who: String,
}

struct Security {
    owner: String,
    /// `None` if there is no list, which allows everything to everyone.
    entries: Option<Vec<Entry>>,
}

impl Security {
    /// Whether nobody but the system and administrators has any of `rights`.
    fn is_closed(&self, rights: u32) -> bool {
        let trusted = |who: &str| [SYSTEM, ADMINISTRATORS, TRUSTED_INSTALLER].contains(&who);
        // An owner can always change the list.
        trusted(&self.owner)
            && self.entries.as_ref().is_some_and(|entries| {
                entries.iter().all(|e| {
                    !e.allows || e.inherit_only || e.rights & rights == 0 || trusted(&e.who)
                })
            })
    }

    fn read(handle: HANDLE, kind: SE_OBJECT_TYPE) -> io::Result<Self> {
        let (mut owner, mut list) = (PSID::default(), std::ptr::null_mut());
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: valid locals. Owner and list point into the descriptor, which is freed last.
        unsafe {
            GetSecurityInfo(
                handle,
                kind,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                Some(&mut list),
                None,
                Some(&mut descriptor),
            )
            .ok()?;
            let _descriptor = Descriptor(descriptor);
            let owner = sid_text(owner)?;
            if list.is_null() {
                let entries = None;
                return Ok(Self { owner, entries });
            }
            let entries = (0..u32::from((*list).AceCount))
                .map(|index| entry(list, index))
                .collect::<io::Result<_>>()?;
            Ok(Self {
                owner,
                entries: Some(entries),
            })
        }
    }
}

/// # Safety
/// `list` must be a valid access list.
unsafe fn entry(list: *const ACL, index: u32) -> io::Result<Entry> {
    const ALLOWED: u8 = 0;
    const DENIED: u8 = 1;
    let mut ace = std::ptr::null_mut();
    // SAFETY: every entry starts with this header. The two simple types then have a mask and a
    // SID, which lies inside the list.
    unsafe {
        GetAce(list, index, &mut ace)?;
        let header = *ace.cast::<ACE_HEADER>();
        let inherit_only = u32::from(header.AceFlags) & INHERIT_ONLY_ACE.0 != 0;
        if header.AceType != ALLOWED && header.AceType != DENIED {
            // A rare kind. Assume the worst.
            return Ok(Entry {
                allows: true,
                inherit_only,
                rights: u32::MAX,
                who: "unknown".into(),
            });
        }
        let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
        Ok(Entry {
            allows: header.AceType == ALLOWED,
            inherit_only,
            rights: (*ace).Mask,
            who: sid_text(PSID((&raw mut (*ace).SidStart).cast()))?,
        })
    }
}

/// # Safety
/// `sid` must be valid.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: the caller vouches for the SID. The string is ours, and freed once.
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let copy = String::from_utf16_lossy(text.as_wide());
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(copy)
    }
}

/// Opens a file or folder to look at it, and never what a link points to.
fn open_itself(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode((READ_CONTROL | FILE_READ_ATTRIBUTES).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
}

fn is_link(file: &File) -> io::Result<bool> {
    Ok(file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
}

fn security_of(file: &File) -> io::Result<Security> {
    Security::read(HANDLE(file.as_raw_handle()), SE_FILE_OBJECT)
}

/// Whether normal users can neither change this folder nor any file directly in it.
pub fn is_safe_program_folder(folder: &Path) -> io::Result<bool> {
    let safe = |path: &Path| -> io::Result<bool> {
        let file = open_itself(path)?;
        Ok(!is_link(&file)? && security_of(&file)?.is_closed(CHANGE))
    };
    if !safe(folder)? {
        return Ok(false);
    }
    for file in std::fs::read_dir(folder)? {
        if !safe(&file?.path())? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether this is a real folder, and only the system and administrators have any access.
pub fn is_private_folder(folder: &Path) -> io::Result<bool> {
    let file = open_itself(folder)?;
    Ok(!is_link(&file)?
        && file.metadata()?.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0
        && security_of(&file)?.is_closed(u32::MAX))
}

/// Makes a folder with exactly the access that `text` describes. Fails if there is one already.
pub fn create_folder(folder: &Path, text: &str) -> windows::core::Result<()> {
    let descriptor = Descriptor::new(text)?;
    // SAFETY: a string and attributes that outlive the call.
    unsafe { CreateDirectoryW(&HSTRING::from(folder), Some(&descriptor.attributes())) }
}

/// Whether the system owns this pipe. Nobody else can give an object that owner.
pub fn is_owned_by_system(pipe: HANDLE) -> bool {
    Security::read(pipe, SE_KERNEL_OBJECT).is_ok_and(|s| s.owner == SYSTEM)
}

/// Fills a buffer of the caller, because Windows puts pointers into it that lead to itself. It
/// must not be moved afterwards. Where the answer has a fixed size, Windows insists on it.
fn token_information<const N: usize, T: Plain>(
    what: TOKEN_INFORMATION_CLASS,
    data: &mut [T; N],
) -> io::Result<()> {
    let mut token = HANDLE::default();
    let mut length = 0;
    // SAFETY: a buffer of the stated size. The token is ours, and closed once.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let read = GetTokenInformation(
            token,
            what,
            Some(data.as_mut_ptr().cast()),
            size_of_val(data) as u32,
            &mut length,
        );
        let _ = CloseHandle(token);
        read?;
    }
    Ok(())
}

/// Numbers, for which any bytes are valid.
trait Plain {}
impl Plain for u32 {}
impl Plain for u64 {}

fn elevation() -> io::Result<bool> {
    let mut data = [0u32];
    token_information(TokenElevation, &mut data)?;
    Ok(data[0] != 0)
}

/// Whether this process has administrator rights in effect.
pub fn is_elevated() -> bool {
    elevation().unwrap_or(false)
}

/// Whether this process was started as administrator by a user who normally works without those
/// rights. Where Windows makes no such difference, nobody could do better than this process.
pub fn is_raised() -> bool {
    let mut data = [0u32];
    token_information(TokenElevationType, &mut data)
        .is_ok_and(|()| data[0] == TokenElevationTypeFull.0 as u32)
}

/// The Windows user of this process, as text.
pub fn own_user() -> io::Result<String> {
    // Room for the structure and the longest SID behind it.
    let mut data = [0u64; 16];
    token_information(TokenUser, &mut data)?;
    // SAFETY: Windows wrote this structure. Its SID lies in the same buffer.
    unsafe { sid_text((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

/// Finds libraries only beside the program and in Windows itself, and not in the current folder
/// or in `PATH`, where normal users may be able to put some. For everything with more rights.
pub fn restrict_libraries() -> windows::core::Result<()> {
    // SAFETY: a plain call.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) }
}

/// Asks Windows, because a user can change the environment variables that elevated programs get.
pub fn known_folder(which: &GUID) -> windows::core::Result<PathBuf> {
    // SAFETY: the string is ours, and freed once.
    unsafe {
        let text = SHGetKnownFolderPath(which, KF_FLAG_DEFAULT, None)?;
        let path = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        Ok(path.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_System};

    const USERS: &str = "S-1-5-32-545";

    fn allow(who: &str, rights: u32) -> Entry {
        Entry {
            allows: true,
            inherit_only: false,
            rights,
            who: who.into(),
        }
    }

    fn security(owner: &str, entries: Vec<Entry>) -> Security {
        Security {
            owner: owner.into(),
            entries: Some(entries),
        }
    }

    /// Without an answer we would never have administrator rights.
    #[test]
    fn windows_tells_whether_we_are_elevated() {
        elevation().unwrap();
    }

    #[test]
    fn only_trusted_users_may_change_a_closed_folder() {
        const READ: u32 = 0x0012_00a9;
        let usual = vec![
            allow(SYSTEM, u32::MAX),
            allow(ADMINISTRATORS, u32::MAX),
            allow(USERS, READ),
        ];
        assert!(security(SYSTEM, usual.clone()).is_closed(CHANGE));
        // Readable by all, so not private.
        assert!(!security(SYSTEM, usual.clone()).is_closed(u32::MAX));
        // The owner can rewrite the list.
        assert!(!security("S-1-5-21-1-2-3-1001", usual.clone()).is_closed(CHANGE));
        for right in [0x2, 0x4, 0x40, 0x1_0000, 0x4_0000, 0x8_0000, 0x4000_0000] {
            let mut open = usual.clone();
            open.push(allow(USERS, READ | right));
            assert!(
                !security(SYSTEM, open.clone()).is_closed(CHANGE),
                "{right:x}"
            );
            // What only new files get does not count for the folder, nor does a refusal.
            let last = open.len() - 1;
            open[last].inherit_only = true;
            assert!(security(SYSTEM, open.clone()).is_closed(CHANGE));
            open[last].inherit_only = false;
            open[last].allows = false;
            assert!(security(SYSTEM, open).is_closed(CHANGE));
        }
        let no_list = Security {
            owner: SYSTEM.into(),
            entries: None,
        };
        assert!(!no_list.is_closed(CHANGE));
    }

    #[test]
    fn real_folders_are_judged_correctly() {
        let programs = known_folder(&FOLDERID_ProgramFiles).unwrap();
        let file = open_itself(&programs).unwrap();
        assert!(security_of(&file).unwrap().is_closed(CHANGE));
        assert!(!is_private_folder(&programs).unwrap());
        let system = known_folder(&FOLDERID_System).unwrap();
        assert!(system.join("ntdll.dll").exists());

        let own = std::env::temp_dir().join(format!("tether-rights-{}", std::process::id()));
        let _ = std::fs::remove_dir(&own);
        std::fs::create_dir(&own).unwrap();
        assert!(!is_safe_program_folder(&own).unwrap());
        assert!(!is_private_folder(&own).unwrap());
        std::fs::remove_dir(&own).unwrap();
    }

    #[test]
    fn the_private_folder_has_no_other_entries() {
        let descriptor = Descriptor::new(PRIVATE_FOLDER).unwrap();
        let (mut present, mut defaulted) = (Default::default(), Default::default());
        let mut list = std::ptr::null_mut();
        // SAFETY: a valid descriptor, which owns the list, and valid locals.
        let entries: Vec<Entry> = unsafe {
            GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut list, &mut defaulted)
                .unwrap();
            (0..u32::from((*list).AceCount))
                .map(|index| entry(list, index).unwrap())
                .collect()
        };
        assert!(present.as_bool());
        assert_eq!(entries.len(), 2);
        assert!(security(ADMINISTRATORS, entries).is_closed(u32::MAX));
        assert!(Descriptor::new("nonsense").is_err());
    }

    #[test]
    fn this_process_knows_its_user() {
        let user = own_user().unwrap();
        let whoami = known_folder(&FOLDERID_System).unwrap().join("whoami.exe");
        let told = std::process::Command::new(whoami)
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let told = String::from_utf8_lossy(&told.stdout).into_owned();
        assert!(told.contains(&format!("\"{user}\"")), "{user}");
        assert_ne!(user, SYSTEM);
    }
}
