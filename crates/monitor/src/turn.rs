//! Only one process at a time may change the real displays for a viewer.
//!
//! Its guard holds a named mutex all the while. So nobody mistakes a changed layout for the usual
//! one: not a host that starts right after another one has crashed, and not whoever would save
//! the layout in Windows.

use crate::Result;
use std::time::Duration;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::{PCWSTR, w};

const NAME: PCWSTR = w!("Local\\TetherDisplayLayout");

/// Belongs to the thread that took it, and ends when dropped.
#[derive(Debug)]
pub struct Turn(HANDLE);

impl Turn {
    /// Waits for the one before to finish. `None` if that takes longer than `limit`.
    pub fn take(limit: Duration) -> Result<Option<Self>> {
        Self::take_as(NAME, limit)
    }

    fn take_as(name: PCWSTR, limit: Duration) -> Result<Option<Self>> {
        // SAFETY: a NUL-terminated name. The handle is ours, and closed once.
        unsafe {
            let mutex = CreateMutexW(None, false, name)?;
            let result = WaitForSingleObject(mutex, limit.as_millis() as u32);
            if result == WAIT_OBJECT_0 || result == WAIT_ABANDONED {
                return Ok(Some(Self(mutex)));
            }
            let _ = CloseHandle(mutex);
        }
        Ok(None)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Whether another process has changed the real displays for a while.
pub(crate) fn is_taken() -> bool {
    is_taken_as(NAME)
}

fn is_taken_as(name: PCWSTR) -> bool {
    // SAFETY: a NUL-terminated name. The handle is ours, and closed once.
    unsafe {
        let mutex = match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, name) {
            Ok(mutex) => mutex,
            // The agent's guard belongs to Windows itself, and others may not open its mutex.
            Err(error) => return error.code() != ERROR_FILE_NOT_FOUND.to_hresult(),
        };
        let result = WaitForSingleObject(mutex, 0);
        let free = result == WAIT_OBJECT_0 || result == WAIT_ABANDONED;
        if free {
            let _ = ReleaseMutex(mutex);
        }
        let _ = CloseHandle(mutex);
        !free
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_after_the_other() {
        let elsewhere = |work: fn() -> bool| std::thread::spawn(work).join().unwrap();
        let name = || w!("Local\\TetherDisplayLayoutTest");
        assert!(!is_taken_as(name()));
        let turn = Turn::take_as(name(), Duration::ZERO).unwrap().unwrap();
        // Whoever has the turn knows what is usual.
        assert!(!is_taken_as(name()));
        assert!(elsewhere(|| is_taken_as(w!(
            "Local\\TetherDisplayLayoutTest"
        ))));
        assert!(elsewhere(|| {
            let other = Turn::take_as(w!("Local\\TetherDisplayLayoutTest"), Duration::ZERO);
            other.unwrap().is_none()
        }));
        drop(turn);
        assert!(elsewhere(|| !is_taken_as(w!(
            "Local\\TetherDisplayLayoutTest"
        ))));
    }
}
