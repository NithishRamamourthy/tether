//! Works with the rights of the person at this machine, even inside a Windows service's agent.

use crate::{MonitorError, Result};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_NO_TOKEN, ERROR_PRIVILEGE_NOT_HELD, HANDLE,
};
use windows::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf};
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken};

/// Gives up the rights that go beyond those of the signed-in user while `work` runs.
pub fn as_user<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    let mut session = 0;
    let mut user = HANDLE::default();
    // SAFETY: plain calls with valid locals.
    let asked = unsafe {
        ProcessIdToSessionId(std::process::id(), &mut session)?;
        WTSQueryUserToken(session, &mut user)
    };
    if let Err(error) = asked {
        // Only the system gets an answer. Everyone else has no more rights than the user, or was
        // given them by the user.
        return if [ERROR_PRIVILEGE_NOT_HELD, ERROR_ACCESS_DENIED]
            .iter()
            .any(|code| error.code() == code.to_hresult())
        {
            work()
        } else if error.code() == ERROR_NO_TOKEN.to_hresult() {
            Err(MonitorError::NobodySignedIn)
        } else {
            Err(error.into())
        };
    }
    /// Takes the rights back, also when `work` panics.
    struct Back;
    impl Drop for Back {
        fn drop(&mut self) {
            // SAFETY: a plain call. Going on with the wrong rights would be worse than ending.
            if unsafe { RevertToSelf() }.is_err() {
                std::process::abort();
            }
        }
    }
    // SAFETY: the token is ours, and closed once.
    let acting = unsafe {
        let acting = ImpersonateLoggedOnUser(user);
        let _ = CloseHandle(user);
        acting
    };
    acting?;
    let _back = Back;
    work()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_process_just_works() {
        assert_eq!(as_user(|| Ok(7)).unwrap(), 7);
        assert!(as_user(|| Err::<(), _>(MonitorError::NotStarted)).is_err());
    }
}
