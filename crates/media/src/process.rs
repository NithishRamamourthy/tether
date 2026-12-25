//! Settings that every process or thread in the video path needs.

use crate::Result;
use windows::Win32::Media::timeBeginPeriod;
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

/// Lets the current thread run ahead of ordinary programs.
pub fn raise_priority() -> Result<()> {
    // SAFETY: the pseudo handle of the current thread is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST)? };
    Ok(())
}
