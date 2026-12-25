//! What really happens on this PC.

use super::{Performer, Stroke, Target};
use crate::message::PowerAction;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, LUID, WPARAM};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_POWEROFF, EWX_REBOOT, ExitWindowsEx, LockWorkStation, SHTDN_REASON_FLAG_PLANNED,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SC_MONITORPOWER, SW_SHOWNORMAL, SendNotifyMessageW, WM_SYSCOMMAND,
};
use windows::core::{Error, HSTRING, PCWSTR};

pub struct Desktop;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

impl Performer for Desktop {
    fn open(&self, target: &Target) -> Result<(), String> {
        open(target)
    }

    fn send(&self, strokes: &[Stroke]) -> usize {
        let inputs: Vec<_> = strokes.iter().map(|stroke| input(*stroke)).collect();
        // SAFETY: initialised structures of the stated size.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize }
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }

    fn now(&self) -> Duration {
        START.elapsed()
    }

    fn power(&self, action: PowerAction) -> Result<(), String> {
        power(action).map_err(|_| "Windows did not allow this".into())
    }
}

/// Opens it as a double click would. The words of an error do not tell what it was.
pub(crate) fn open(target: &Target) -> Result<(), String> {
    let file = HSTRING::from(&target.file);
    let arguments = HSTRING::from(&target.arguments);
    let folder = target.folder.as_ref().map(HSTRING::from);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // This thread may end right after, and nobody may be there to close a message.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        lpDirectory: folder
            .as_ref()
            .map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: COM is given back on the same thread if it was started here. The structure states
    // its size, and its strings outlive the call.
    let result = unsafe {
        let started =
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let result = ShellExecuteExW(&mut info);
        if started {
            CoUninitialize();
        }
        result
    };
    result.map_err(|_| "The PC could not open it".into())
}

fn input(stroke: Stroke) -> INPUT {
    let (key, scan, mut flags, down) = match stroke {
        Stroke::Letter(letter, down) => (VIRTUAL_KEY(0), letter, KEYEVENTF_UNICODE, down),
        Stroke::Key(key, down) => {
            // SAFETY: a plain call. Some programs look at the position of a key only.
            let scan = unsafe { MapVirtualKeyW(key.into(), MAPVK_VK_TO_VSC) };
            let flags = if is_extended(VIRTUAL_KEY(key)) {
                KEYEVENTF_EXTENDEDKEY
            } else {
                KEYBD_EVENT_FLAGS(0)
            };
            (VIRTUAL_KEY(key), scan as u16, flags, down)
        }
    };
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

/// Keys that share their position with one on the number pad, or came later than the first PCs.
fn is_extended(key: VIRTUAL_KEY) -> bool {
    let navigation = [
        VK_INSERT, VK_DELETE, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN,
    ];
    let others = [
        VK_LWIN,
        VK_RMENU,
        VK_APPS,
        VK_DIVIDE,
        VK_NUMLOCK,
        VK_SNAPSHOT,
    ];
    navigation.contains(&key)
        || others.contains(&key)
        || (VK_BROWSER_BACK.0..=VK_LAUNCH_APP2.0).contains(&key.0)
}

/// `SC_MONITORPOWER` for a screen that goes off.
const OFF: isize = 2;

fn power(action: PowerAction) -> windows::core::Result<()> {
    // SAFETY: plain calls. The message goes to all windows, whose default procedure turns the
    // screen off, and it does not wait for them.
    unsafe {
        match action {
            PowerAction::Lock => LockWorkStation(),
            PowerAction::ScreenOff => SendNotifyMessageW(
                HWND_BROADCAST,
                WM_SYSCOMMAND,
                WPARAM(SC_MONITORPOWER as usize),
                LPARAM(OFF),
            ),
            PowerAction::Sleep => {
                may_shut_down()?;
                // Neither hibernate, nor force, nor ignore what may wake it.
                if SetSuspendState(0, 0, 0) == 0 {
                    return Err(Error::from_thread());
                }
                Ok(())
            }
            // Without a flag that forces them, programs can still ask to save.
            PowerAction::Restart => {
                may_shut_down()?;
                ExitWindowsEx(EWX_REBOOT, SHTDN_REASON_FLAG_PLANNED)
            }
            PowerAction::ShutDown => {
                may_shut_down()?;
                ExitWindowsEx(EWX_POWEROFF, SHTDN_REASON_FLAG_PLANNED)
            }
        }
    }
}

/// Each user has this right, but a process must switch it on.
fn may_shut_down() -> windows::core::Result<()> {
    let mut token = HANDLE::default();
    let mut id = LUID::default();
    // SAFETY: valid locals, and a structure with one privilege, as it says. The token is ours and
    // is closed once.
    unsafe {
        LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut id)?;
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )?;
        let wanted = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: id,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let result = AdjustTokenPrivileges(token, false, Some(&wanted), 0, None, None);
        let _ = CloseHandle(token);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_become_the_right_input() {
        let of = |stroke| {
            // SAFETY: `input` always makes keyboard input.
            unsafe { input(stroke).Anonymous.ki }
        };
        let up = of(Stroke::Key(VK_LEFT.0, false));
        assert_eq!(up.wVk, VK_LEFT);
        assert_eq!(up.dwFlags, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
        let letter = of(Stroke::Letter(0x20AC, true));
        assert_eq!((letter.wVk.0, letter.wScan), (0, 0x20AC));
        assert_eq!(letter.dwFlags, KEYEVENTF_UNICODE);
        let plain = of(Stroke::Key(VK_CONTROL.0, true));
        assert_eq!(plain.dwFlags, KEYBD_EVENT_FLAGS(0));
        assert_ne!(plain.wScan, 0);
    }

    /// Nothing is started: there is no such file.
    #[test]
    fn a_missing_program_is_told_without_its_path() {
        let target = Target::parse(r"C:\tether-no-such-folder\private.exe").unwrap();
        let words = open(&target).unwrap_err();
        assert!(!words.contains("private"));
    }

    /// Only switches the right on, for this test's own process.
    #[test]
    fn the_right_to_shut_down_can_be_had() {
        may_shut_down().unwrap();
    }
}
