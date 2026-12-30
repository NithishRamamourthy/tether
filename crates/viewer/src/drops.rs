//! Files that are dropped on the picture. They go to the clipboard, which both machines share, and
//! are pasted at that place on the other one.

use std::time::Duration;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::{DragFinish, DragQueryPoint, HDROP};
use windows::core::Result;

/// The other machine has to hear of the new clipboard before it can paste.
pub const HEARD: Duration = Duration::from_millis(500);

/// Puts the files on the clipboard. Returns where in the window they were dropped.
pub fn take(window: HWND, dropped: HDROP) -> Result<POINT> {
    let mut at = POINT::default();
    // SAFETY: the handle comes from the current message, and is ours until `DragFinish`.
    unsafe {
        let _ = DragQueryPoint(dropped, &mut at);
        let copied = copy(HGLOBAL(dropped.0));
        DragFinish(dropped);
        let copied = copied?;
        if let Err(error) = offer(window, copied) {
            let _ = GlobalFree(Some(copied));
            return Err(error);
        }
    }
    Ok(at)
}

/// SAFETY: `block` must be a live block of global memory.
unsafe fn copy(block: HGLOBAL) -> Result<HGLOBAL> {
    // SAFETY: both blocks have the same size, and are locked while they are used.
    unsafe {
        let size = GlobalSize(block);
        let new = GlobalAlloc(GMEM_MOVEABLE, size)?;
        let (from, to) = (GlobalLock(block), GlobalLock(new));
        if !from.is_null() && !to.is_null() {
            to.cast::<u8>().copy_from_nonoverlapping(from.cast(), size);
        }
        let _ = GlobalUnlock(block);
        let _ = GlobalUnlock(new);
        Ok(new)
    }
}

/// SAFETY: `files` must hold a list of files. If this works, it belongs to Windows.
unsafe fn offer(window: HWND, files: HGLOBAL) -> Result<()> {
    // SAFETY: a window of this thread, and as the caller promises.
    unsafe {
        OpenClipboard(Some(window))?;
        let result = EmptyClipboard()
            .and_then(|()| SetClipboardData(CF_HDROP.0.into(), Some(HANDLE(files.0))));
        let _ = CloseClipboard();
        result.map(drop)
    }
}
