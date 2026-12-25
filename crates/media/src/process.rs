//! Settings that every process or thread in the video path needs.

use crate::Result;
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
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

/// Keeps the display and the computer from going to sleep while the current thread lives.
pub fn stay_awake() {
    // SAFETY: a plain call. The request ends with the thread.
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    }
}

/// Lets the current thread run ahead of ordinary programs.
pub fn raise_priority() -> Result<()> {
    // SAFETY: the pseudo handle of the current thread is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST)? };
    Ok(())
}
