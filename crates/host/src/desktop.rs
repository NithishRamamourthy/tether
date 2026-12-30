//! Follows the user to the lock screen and to permission prompts.
//!
//! Windows shows those on a desktop of their own, which only the system itself may open. So this
//! does something only in the agent that the Windows service starts. Everywhere else such a
//! prompt interrupts the picture, and the capture recovers once it is gone.
//!
//! Each thread belongs to one desktop: capturing, sending input and asking for the pointer all
//! apply to that one. A notification would not say when the new desktop can be opened, so each
//! thread looks for itself. That takes microseconds.

use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
use windows::Win32::Security::{
    GetTokenInformation, IsWellKnownSid, TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetThreadDesktop,
    GetUserObjectInformationW, HDESK, OpenInputDesktop, SetThreadDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId, OpenProcessToken};

const INTERVAL: Duration = Duration::from_millis(50);

/// Whether this process has the rights of Windows itself, as the agent does.
pub fn is_system() -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    *KNOWN.get_or_init(|| {
        // Room for the structure and the longest SID behind it, with the right alignment.
        let mut user = [0u64; 16];
        let mut token = HANDLE::default();
        let mut length = 0;
        // SAFETY: a buffer of the stated size. On success it starts with a TOKEN_USER, whose SID
        // lies in the same buffer. The token is ours and closed once.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let read = GetTokenInformation(
                token,
                TokenUser,
                Some(user.as_mut_ptr().cast()),
                size_of_val(&user) as u32,
                &mut length,
            );
            let _ = CloseHandle(token);
            read.is_ok()
                && IsWellKnownSid(
                    (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid,
                    WinLocalSystemSid,
                )
                .as_bool()
        }
    })
}

/// Whether the person at this machine sees a desktop that this process may not open: the lock
/// screen or a permission prompt.
pub fn is_out_of_reach() -> bool {
    // SAFETY: a plain call. What it opens is closed once.
    unsafe {
        let input = OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0),
        );
        input.map(|desktop| CloseDesktop(desktop)).is_err()
    }
}

/// Keeps the current thread on the desktop that the person at this machine sees.
///
/// The thread must own no windows and no hooks, or Windows does not let it move.
#[derive(Default)]
pub struct Follower {
    /// Ours, and in use by this thread.
    current: Option<HDESK>,
    /// Where the thread started. It needs no closing.
    first: Option<HDESK>,
    checked: Option<Instant>,
}

impl Follower {
    /// Call it often. Most calls do nothing. Returns false if the thread cannot move, for example
    /// because a driver has made a window on it. A new thread can.
    pub fn follow(&mut self) -> bool {
        if !is_system() || self.checked.is_some_and(|at| at.elapsed() < INTERVAL) {
            return true;
        }
        self.checked = Some(Instant::now());
        // SAFETY: plain calls. Whichever desktop the thread does not use afterwards is closed.
        unsafe {
            // Fails for a moment while Windows switches. The next call tries again.
            let Ok(input) = OpenInputDesktop(
                DESKTOP_CONTROL_FLAGS(0),
                false,
                DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0),
            ) else {
                return true;
            };
            let own = GetThreadDesktop(GetCurrentThreadId()).ok();
            if name(input) == own.and_then(name) {
                let _ = CloseDesktop(input);
            } else if SetThreadDesktop(input).is_err() {
                let _ = CloseDesktop(input);
                return false;
            } else if let Some(previous) = self.current.replace(input) {
                let _ = CloseDesktop(previous);
            } else {
                self.first = own;
            }
        }
        true
    }

    /// The name of the desktop that this thread is on.
    pub fn place(&self) -> String {
        // SAFETY: a plain call. The handle needs no closing.
        let own = unsafe { GetThreadDesktop(GetCurrentThreadId()) }.ok();
        String::from_utf16_lossy(&own.and_then(name).unwrap_or_default())
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        // Windows refuses to close a desktop in use, so go back first.
        if let (Some(current), Some(first)) = (self.current.take(), self.first) {
            // SAFETY: the first one belongs to the process, and the other is ours, closed once.
            unsafe {
                let _ = SetThreadDesktop(first);
                let _ = CloseDesktop(current);
            }
        }
    }
}

fn name(desktop: HDESK) -> Option<Vec<u16>> {
    let mut text = [0u16; 128];
    let mut bytes = 0;
    // SAFETY: a buffer of the stated size. Windows checks the handle.
    unsafe {
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(text.as_mut_ptr().cast()),
            size_of_val(&text) as u32,
            Some(&mut bytes),
        )
    }
    .ok()?;
    Some(text.into_iter().take_while(|&c| c != 0).collect())
}

type Tell = Box<dyn Fn(&str) + Send + Sync>;
static NEWS: OnceLock<Tell> = OnceLock::new();

/// Hears which desktop is shown to viewers. Without the lines, a log would not tell why a picture
/// stood still.
pub fn on_news(tell: impl Fn(&str) + Send + Sync + 'static) {
    let _ = NEWS.set(Box::new(tell));
}

pub(crate) fn news(line: &str) {
    if let Some(tell) = NEWS.get() {
        tell(line);
    }
}

static ATTENTION: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Says how to press Ctrl+Alt+Del. Only a Windows service can, so without one nothing happens.
pub fn on_secure_attention(press: impl Fn() + Send + Sync + 'static) {
    let _ = ATTENTION.set(Box::new(press));
}

pub(crate) fn secure_attention() {
    if let Some(press) = ATTENTION.get() {
        press();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests run as a normal user, or as an administrator, but never as the system.
    #[test]
    fn a_normal_process_stays_where_it_is() {
        assert!(!is_system());
        let mut follower = Follower::default();
        assert!(follower.follow());
        assert!(follower.current.is_none() && follower.checked.is_none());
    }

    #[test]
    fn desktops_have_names() {
        // SAFETY: a plain call. The handle needs no closing.
        let own = unsafe { GetThreadDesktop(GetCurrentThreadId()) }.unwrap();
        assert!(name(own).is_some_and(|n| !n.is_empty()));
        assert_eq!(name(HDESK::default()), None);
    }
}
