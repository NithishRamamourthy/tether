//! Starting with Windows. Windows itself keeps the list, for each user, and its settings can turn
//! an entry off. So nothing of this is in our settings.

use std::path::Path;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, Result, w};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows notes what the user has turned off in its settings.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: PCWSTR = w!("Tether");
/// Starts without showing the window.
pub const QUIET: &str = "--quiet";

fn line(program: &Path) -> String {
    format!("\"{}\" {QUIET}", program.display())
}

/// Whether the first byte of Windows' note turns the entry off.
fn is_refused(note: Option<u8>) -> bool {
    note.is_some_and(|note| note & 1 != 0)
}

fn read(path: &str, kinds: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let mut bytes = vec![0; 2048];
    let mut size = bytes.len() as u32;
    // SAFETY: strings that outlive the call, and a buffer with its true size.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(path),
            NAME,
            kinds,
            None,
            Some(bytes.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    bytes.truncate(size as usize);
    (result == ERROR_SUCCESS).then_some(bytes)
}

/// Whether this copy starts with Windows.
pub fn is_on() -> bool {
    let Ok(program) = std::env::current_exe() else {
        return false;
    };
    let wanted: Vec<u8> = line(&program)
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let note = read(APPROVED, RRF_RT_REG_BINARY).and_then(|note| note.first().copied());
    read(RUN, RRF_RT_REG_SZ).is_some_and(|line| line == wanted) && !is_refused(note)
}

pub fn set(on: bool) -> Result<()> {
    // Without a note, Windows starts it.
    delete(HKEY_CURRENT_USER, APPROVED)?;
    if !on {
        return delete(HKEY_CURRENT_USER, RUN);
    }
    let program = std::env::current_exe()?;
    let line = HSTRING::from(line(&program));
    let size = (line.len() as u32 + 1) * 2;
    // SAFETY: strings that outlive the call. The text ends with a zero, which `size` counts.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN),
            NAME,
            REG_SZ.0,
            Some(line.as_ptr().cast()),
            size,
        )
    }
    .ok()
}

fn delete(root: HKEY, path: &str) -> Result<()> {
    // SAFETY: a root that is always open, and strings that outlive the call.
    let result = unsafe { RegDeleteKeyValueW(root, &HSTRING::from(path), NAME) };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    result.ok()
}

/// For the uninstaller: removes the entry of everybody who is signed in. Windows skips the
/// entries of others, because the program is gone.
pub fn remove_for_all() {
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut size = name.len() as u32;
        // SAFETY: a buffer with its true size.
        let result = unsafe {
            RegEnumKeyExW(
                HKEY_USERS,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut size,
                None,
                None,
                None,
                None,
            )
        };
        if result != ERROR_SUCCESS {
            break;
        }
        let user = String::from_utf16_lossy(&name[..size as usize]);
        for path in [RUN, APPROVED] {
            // Some of them belong to Windows itself and cannot be changed, which is fine.
            let _ = delete(HKEY_USERS, &format!(r"{user}\{path}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_quoted() {
        let line = line(Path::new(r"C:\Program Files\Tether\tether.exe"));
        assert_eq!(line, r#""C:\Program Files\Tether\tether.exe" --quiet"#);
    }

    #[test]
    fn what_windows_notes_is_respected() {
        assert!(!is_refused(None));
        assert!(!is_refused(Some(2)));
        assert!(is_refused(Some(3)));
    }
}
