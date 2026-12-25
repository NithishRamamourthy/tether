//! Tells the process that added the virtual display when a person takes it away.
//!
//! Windows also drops the display by itself, for example when a program leaves an exclusive full
//! screen and Windows returns to its saved layout. Only the person's wish should end a session,
//! and it can come from another process: the window, or the command line.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, Result, w};

const NAME: PCWSTR = w!("Global\\TetherMonitorRemoved");
/// The system and administrators may do everything, and whoever is signed in may set it (2) and
/// wait for it (0x100000).
const ACCESS: PCWSTR = w!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x100002;;;IU)");

/// Stays set from a removal until the display is added again.
#[derive(Debug)]
pub struct Removal(HANDLE);

// SAFETY: an event can be used from every thread.
unsafe impl Send for Removal {}

impl Removal {
    /// For the process that adds the display. Forgets earlier removals.
    pub fn watch() -> Result<Self> {
        Self::create(NAME)
    }

    fn create(name: PCWSTR) -> Result<Self> {
        let mut access = PSECURITY_DESCRIPTOR::default();
        // SAFETY: NUL-terminated strings and valid locals. Windows allocated the descriptor,
        // which is freed once, after its last use.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                ACCESS,
                SDDL_REVISION_1,
                &mut access,
                None,
            )?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: access.0,
                bInheritHandle: false.into(),
            };
            let rights = EVENT_MODIFY_STATE.0 | SYNCHRONIZATION_SYNCHRONIZE.0;
            let event = CreateEventExW(Some(&attributes), name, CREATE_EVENT_MANUAL_RESET, rights);
            LocalFree(Some(HLOCAL(access.0)));
            let removal = Self(event?);
            ResetEvent(removal.0)?;
            Ok(removal)
        }
    }

    pub fn is_wanted(&self) -> bool {
        // SAFETY: our own handle.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for Removal {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Lets whoever added the display know. Nobody may be there, so there is nothing to report.
pub fn announce() {
    announce_as(NAME);
}

fn announce_as(name: PCWSTR) {
    // SAFETY: a NUL-terminated name, and a handle that is ours and closed once.
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, name) {
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_is_noticed_until_the_display_is_added_again() {
        let name = w!("Local\\TetherMonitorRemovedTest");
        announce_as(name);
        let removal = Removal::create(name).unwrap();
        assert!(!removal.is_wanted());
        announce_as(name);
        assert!(removal.is_wanted());
        assert!(removal.is_wanted());
        assert!(!Removal::create(name).unwrap().is_wanted());
    }
}
