//! Files that are dropped on a window of ours, to go to the other machine. They go to the clipboard, which both machines share, and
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::UI::Shell::DragQueryFileW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_POPUP,
    };
    use windows::core::w;

    #[test]
    #[ignore = "changes the clipboard"]
    fn dropped_files_go_to_the_clipboard() {
        // A header of 20 bytes, where the names begin, and that they are in UTF-16.
        let mut list = vec![
            20u8, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0,
        ];
        list.extend(
            "C:\\a.txt\0C:\\b\0\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        // SAFETY: the block is as large as what is copied into it, and the window is ours.
        unsafe {
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                9,
                9,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let block = GlobalAlloc(GMEM_MOVEABLE, list.len()).unwrap();
            let start = GlobalLock(block).cast::<u8>();
            start.copy_from_nonoverlapping(list.as_ptr(), list.len());
            let _ = GlobalUnlock(block);
            let at = take(window, HDROP(block.0)).unwrap();
            assert_eq!((at.x, at.y), (7, 9));
            OpenClipboard(Some(window)).unwrap();
            let files = HDROP(GetClipboardData(CF_HDROP.0.into()).unwrap().0);
            assert_eq!(DragQueryFileW(files, u32::MAX, None), 2);
            let mut name = [0; 20];
            let len = DragQueryFileW(files, 1, Some(&mut name)) as usize;
            assert_eq!(String::from_utf16_lossy(&name[..len]), r"C:\b");
            EmptyClipboard().unwrap();
            CloseClipboard().unwrap();
            DestroyWindow(window).unwrap();
        }
    }
}
