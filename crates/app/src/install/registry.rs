//! The entry in Windows' list of installed apps, and the setting that Ctrl+Alt+Del needs.

use std::path::Path;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

const APP: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Tether");
/// What has to be put back. Normal users can read it, but not change it.
const OWN: PCWSTR = w!(r"SOFTWARE\Tether");
const BEFORE: PCWSTR = w!("SoftwareSASGenerationBefore");
const POLICIES: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System");
const ATTENTION: PCWSTR = w!("SoftwareSASGeneration");

/// Lets services press Ctrl+Alt+Del. Another bit does the same for accessibility programs.
const SERVICES: u32 = 1;
/// Notes that there was no value.
const NONE: u32 = u32::MAX;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: our own key, closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn check(code: WIN32_ERROR) -> Result<()> {
    if code == ERROR_SUCCESS || code == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(Error::from_hresult(code.to_hresult()))
    }
}

impl Key {
    fn create(path: PCWSTR) -> Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: a static string and a valid local. The key is ours.
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                path,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        }
        .ok()?;
        Ok(Self(key))
    }

    fn set(&self, name: PCWSTR, value: &Value) -> Result<()> {
        let (kind, bytes) = match value {
            Value::Number(number) => (REG_DWORD, number.to_le_bytes().to_vec()),
            Value::Text(text) => {
                let text = text.encode_utf16().chain([0]);
                (REG_SZ, text.flat_map(u16::to_le_bytes).collect())
            }
        };
        // SAFETY: a live key, and a string and bytes that outlive the call.
        unsafe { RegSetValueExW(self.0, name, None, kind, Some(&bytes)) }.ok()
    }

    fn delete(&self, name: PCWSTR) -> Result<()> {
        // SAFETY: a live key and a string that outlives the call.
        check(unsafe { RegDeleteValueW(self.0, name) })
    }
}

fn number(path: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4);
    // SAFETY: static strings, and a buffer of the stated size.
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            path,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    (code == ERROR_SUCCESS).then_some(value)
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Text(String),
    Number(u32),
}

/// What Windows shows, and how it removes the app.
fn app_values(program: &Path, size_kb: u32) -> Vec<(&'static str, Value)> {
    let text = |text: String| Value::Text(text);
    let folder = program.parent().unwrap_or(program).display().to_string();
    vec![
        ("DisplayName", text("Tether".into())),
        ("DisplayVersion", text(env!("CARGO_PKG_VERSION").into())),
        ("Publisher", text("Tether".into())),
        ("DisplayIcon", text(program.display().to_string())),
        ("InstallLocation", text(folder)),
        (
            "UninstallString",
            text(crate::service::launch::command_line(program, "uninstall")),
        ),
        ("EstimatedSize", Value::Number(size_kb)),
        ("NoModify", Value::Number(1)),
        ("NoRepair", Value::Number(1)),
    ]
}

pub fn add_app(program: &Path, size_kb: u32) -> Result<()> {
    let key = Key::create(APP)?;
    for (name, value) in app_values(program, size_kb) {
        key.set(PCWSTR(HSTRING::from(name).as_ptr()), &value)?;
    }
    Ok(())
}

pub fn remove_app() -> Result<()> {
    // SAFETY: a static string.
    check(unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, APP) })
}

/// The value that lets services press Ctrl+Alt+Del, unless they may already.
fn allowing(now: Option<u32>) -> Option<u32> {
    let now = now.unwrap_or(0);
    (now & SERVICES == 0).then_some(now | SERVICES)
}

#[derive(Debug, PartialEq)]
enum Restore {
    /// Somebody changed it since, or we never did.
    Leave,
    Delete,
    Set(u32),
}

fn restoring(now: Option<u32>, before: Option<u32>) -> Restore {
    match before {
        Some(NONE) if now == allowing(None) => Restore::Delete,
        Some(before) if before != NONE && now == allowing(Some(before)) => Restore::Set(before),
        _ => Restore::Leave,
    }
}

pub fn allow_attention() -> Result<()> {
    let now = number(POLICIES, ATTENTION);
    if let Some(new) = allowing(now) {
        // First note what was there, so that it is never lost.
        Key::create(OWN)?.set(BEFORE, &Value::Number(now.unwrap_or(NONE)))?;
        Key::create(POLICIES)?.set(ATTENTION, &Value::Number(new))?;
    }
    Ok(())
}

pub fn restore_attention() -> Result<()> {
    match restoring(number(POLICIES, ATTENTION), number(OWN, BEFORE)) {
        Restore::Leave => {}
        Restore::Delete => Key::create(POLICIES)?.delete(ATTENTION)?,
        Restore::Set(before) => {
            Key::create(POLICIES)?.set(ATTENTION, &Value::Number(before))?;
        }
    }
    // SAFETY: a static string.
    check(unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, OWN) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_to_uninstall_is_quoted() {
        let program = Path::new(r"C:\Program Files\Tether\tether.exe");
        let values = app_values(program, 5);
        let value = |name| values.iter().find(|(n, _)| *n == name).unwrap().1.clone();
        assert_eq!(
            value("UninstallString"),
            Value::Text(r#""C:\Program Files\Tether\tether.exe" uninstall"#.into())
        );
        assert_eq!(
            value("InstallLocation"),
            Value::Text(r"C:\Program Files\Tether".into())
        );
    }

    #[test]
    fn the_setting_is_changed_only_if_needed() {
        assert_eq!(allowing(None), Some(1));
        assert_eq!(allowing(Some(0)), Some(1));
        assert_eq!(allowing(Some(1)), None);
        assert_eq!(allowing(Some(2)), Some(3));
        assert_eq!(allowing(Some(3)), None);
    }

    #[test]
    fn the_setting_goes_back_to_what_it_was() {
        assert_eq!(restoring(Some(1), Some(NONE)), Restore::Delete);
        assert_eq!(restoring(Some(1), Some(0)), Restore::Set(0));
        assert_eq!(restoring(Some(3), Some(2)), Restore::Set(2));
        // We changed nothing.
        assert_eq!(restoring(Some(1), None), Restore::Leave);
        // Somebody else did, afterwards.
        assert_eq!(restoring(Some(3), Some(NONE)), Restore::Leave);
        assert_eq!(restoring(None, Some(0)), Restore::Leave);
    }

    #[test]
    fn reading_a_missing_value_gives_nothing() {
        assert_eq!(number(w!(r"SOFTWARE\Tether\No such key"), BEFORE), None);
    }
}
