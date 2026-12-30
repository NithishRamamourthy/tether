//! Settings that every process or thread in the video path needs.

use crate::Result;
use std::ffi::c_void;
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH, D3DKMTSetProcessSchedulingPriorityClass,
};
use windows::Win32::Foundation::{HANDLE, TRUE};
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_INTERFACE_INFO_LIST, WlanCloseHandle, WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle,
    WlanSetInterface, wlan_intf_opcode_background_scan_enabled,
    wlan_intf_opcode_media_streaming_mode,
};
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

/// Call once, before creating any window.
pub fn prepare() -> Result<()> {
    // SAFETY: plain calls without pointers. Windows undoes the timer setting at exit.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        timeBeginPeriod(1);
    }
    Ok(())
}

/// Keeps the display and the computer from going to sleep, until this thread takes it back or
/// ends.
pub fn stay_awake(on: bool) {
    let what = if on {
        ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
    } else {
        Default::default()
    };
    // SAFETY: a plain call. The request ends with the thread.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | what) };
}

/// Lets the current thread run ahead of ordinary programs.
pub fn raise_priority() -> Result<()> {
    // SAFETY: the pseudo handle of the current thread is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST)? };
    Ok(())
}

/// Lets the little work that this process gives the graphics card go before a game that fills it.
/// The game may lose a few frames for that.
///
/// Not the "realtime" class, with which some drivers are known to hang.
pub fn run_ahead_of_games() {
    // SAFETY: the pseudo handle of the current process is always valid. Windows may refuse, and
    // then all is as before.
    unsafe {
        let _ = D3DKMTSetProcessSchedulingPriorityClass(
            GetCurrentProcess(),
            D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH,
        );
    }
}

/// Keeps Windows from looking for other Wi-Fi networks, for which it leaves the channel for a
/// moment. Windows goes back to its habits when this is dropped, or when the process ends.
pub struct QuietWifi(HANDLE);

impl QuietWifi {
    /// `None` on a machine without Wi-Fi.
    pub fn start() -> Option<Self> {
        let (mut version, mut handle) = (0, HANDLE::default());
        // SAFETY: both out-parameters are valid locals.
        if unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) } != 0 {
            return None;
        }
        let wifi = Self(handle);
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: Windows allocates a list with as many entries as it says, which we free once
        // after the last use. Each setting is a BOOL passed with its size. Failures are harmless.
        unsafe {
            if WlanEnumInterfaces(wifi.0, None, &mut list) != 0 || list.is_null() {
                return None;
            }
            let count = (*list).dwNumberOfItems as usize;
            let first = (&raw const (*list).InterfaceInfo).cast();
            let all: &[windows::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO] =
                std::slice::from_raw_parts(first, count);
            for card in all {
                for (setting, value) in [
                    (wlan_intf_opcode_background_scan_enabled, !TRUE),
                    (wlan_intf_opcode_media_streaming_mode, TRUE),
                ] {
                    let value = (&raw const value).cast::<c_void>();
                    let size = size_of_val(&TRUE) as u32;
                    WlanSetInterface(wifi.0, &card.InterfaceGuid, setting, size, value, None);
                }
            }
            WlanFreeMemory(list.cast());
            (count > 0).then_some(wifi)
        }
    }
}

impl Drop for QuietWifi {
    fn drop(&mut self) {
        // SAFETY: opened in `start`, and closed only here.
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_can_be_quieted_twice_at_once_or_be_missing() {
        let both = (QuietWifi::start(), QuietWifi::start());
        assert_eq!(both.0.is_some(), both.1.is_some());
    }
}
