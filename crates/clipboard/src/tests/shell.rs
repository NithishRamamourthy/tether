//! The real clipboard of Windows and the real paste of Explorer, but not the user's.
//!
//! Windows gives each window station a clipboard of its own. The tests start themselves again as
//! new processes that move to a station nobody sees, and work there.

use super::*;
use crate::board::Board;
use std::os::windows::ffi::OsStrExt;
use std::process::Command;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINTL, WPARAM,
};
use windows::Win32::System::Com::IBindCtx;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};
use windows::Win32::System::Ole::{CF_HDROP, OleInitialize};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, IDropTarget, OleGetClipboard};
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, GetProcessWindowStation, GetUserObjectInformationW,
    HWINSTA, SetProcessWindowStation, UOI_NAME,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, STARTUPINFOW,
    WaitForSingleObject,
};
use windows::Win32::UI::Shell::{BHID_SFUIObject, IShellItem, SHCreateItemFromParsingName};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_RENDERFORMAT, WNDCLASSW,
};
use windows::core::{HSTRING, PWSTR, w};

const PASTE_INTO: &str = "TETHER_CLIPBOARD_PASTE_INTO";
/// Everything that a process may do with a window station or desktop.
const ALL: u32 = 0x000F_037F;

/// All processes of a user share the one hidden station, and so its clipboard.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The name of a desktop that nobody sees. It exists until this process ends.
fn hidden_desktop() -> &'static str {
    static DESKTOP: OnceLock<String> = OnceLock::new();
    // SAFETY: valid names. Nothing else in this process uses windows while it is switched over.
    DESKTOP.get_or_init(|| unsafe {
        let usual = GetProcessWindowStation().unwrap();
        let station = CreateWindowStationW(None, 0, ALL, None).unwrap();
        SetProcessWindowStation(station).unwrap();
        let desktop = CreateDesktopW(w!("Tether"), None, None, Default::default(), ALL, None);
        SetProcessWindowStation(usual).unwrap();
        desktop.unwrap();
        format!("{}\\Tether\0", station_name(station))
    })
}

/// Runs an ignored test of this file in a new process on the hidden desktop.
fn run_hidden(test: &str) {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let mut desktop: Vec<u16> = hidden_desktop().encode_utf16().collect();
    let folder = Folder::new();
    let output = folder.write("output.txt", b"");
    let program = std::env::current_exe().unwrap();
    let arguments = "--ignored --nocapture --test-threads=1";
    let mut command: Vec<u16> = format!(
        "cmd /c \"\"{}\" --exact tests::shell::{test} {arguments} > \"{}\" 2>&1\"\0",
        program.display(),
        output.display()
    )
    .encode_utf16()
    .collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: all pointers are valid, and the handles are closed.
    let code = unsafe {
        let line = Some(PWSTR(command.as_mut_ptr()));
        let flags = CREATE_NO_WINDOW;
        CreateProcessW(
            None,
            line,
            None,
            None,
            false,
            flags,
            None,
            None,
            &startup,
            &mut process,
        )
        .unwrap();
        WaitForSingleObject(process.hProcess, 60_000);
        let mut code = 0;
        GetExitCodeProcess(process.hProcess, &mut code).unwrap();
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
        code
    };
    let output = String::from_utf8_lossy(&fs::read(output).unwrap()).into_owned();
    assert!(code == 0 && output.contains("1 passed"), "{output}");
}

/// Whether this process may touch the clipboard, which it must not on the user's own desktop.
fn is_hidden() -> bool {
    // SAFETY: a plain call.
    let own = unsafe { GetProcessWindowStation() }.unwrap();
    !station_name(own).to_lowercase().starts_with("winsta0")
}

fn station_name(station: HWINSTA) -> String {
    let mut name = [0u16; 100];
    let size = size_of_val(&name) as u32;
    let out = name.as_mut_ptr().cast();
    // SAFETY: the buffer has the size that is given.
    unsafe {
        GetUserObjectInformationW(HANDLE(station.0), UOI_NAME, Some(out), size, None).unwrap();
    }
    let len = name.iter().position(|c| *c == 0).unwrap();
    String::from_utf16(&name[..len]).unwrap()
}

fn retry<T>(mut what: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(result) = what() {
            return result;
        }
        assert!(start.elapsed() < SOON, "it took too long");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Puts these formats on the clipboard like any other program would.
fn put(all: &[(u32, &[u8])]) {
    // SAFETY: the clipboard is open, and takes over the memory, which has room for the bytes.
    unsafe {
        retry(|| OpenClipboard(None).ok());
        EmptyClipboard().unwrap();
        for (format, bytes) in all {
            let block: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
            let start = GlobalLock(block).cast::<u8>();
            start.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            let _ = GlobalUnlock(block);
            SetClipboardData(*format, Some(HANDLE(block.0))).unwrap();
        }
        CloseClipboard().unwrap();
    }
}

/// Reads text like any other program would.
fn paste_text() -> Option<String> {
    // SAFETY: the clipboard is open, and its text ends with a zero.
    unsafe {
        retry(|| OpenClipboard(None).ok());
        let text = GetClipboardData(number(Format::Text)).ok().map(|memory| {
            let memory = HGLOBAL(memory.0);
            let text = windows::core::PCWSTR(GlobalLock(memory).cast());
            let text = text.to_string().unwrap();
            let _ = GlobalUnlock(memory);
            text
        });
        CloseClipboard().unwrap();
        text
    }
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// What Explorer puts on the clipboard for copied files.
fn drop_list(paths: &[PathBuf]) -> Vec<u8> {
    let mut bytes = vec![0; 20];
    bytes[0] = 20;
    bytes[16] = 1;
    for path in paths {
        let path = path.as_os_str().encode_wide().chain([0]);
        bytes.extend(path.flat_map(u16::to_le_bytes));
    }
    bytes.extend([0, 0]);
    bytes
}

fn is_there(format: u32) -> bool {
    // SAFETY: a plain call.
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

#[test]
fn copies_are_noticed() {
    run_hidden("copies_are_noticed_hidden");
}

#[test]
#[ignore = "started by copies_are_noticed"]
fn copies_are_noticed_hidden() {
    if !is_hidden() {
        return;
    }
    let text = number(Format::Text);
    put(&[(text, &wide("before\0"))]);
    let (copied, mut copies) = unbounded_channel();
    let board = Board::start(copied).unwrap();
    let mut next = || retry(|| copies.try_recv().ok());
    assert_eq!(next().text.unwrap(), wide("before"));

    let html = number(Format::Html);
    put(&[
        (text, &wide("words\0 and rubbish")),
        (html, b"<b>words</b>"),
    ]);
    let new = next();
    assert_eq!(new.text.unwrap(), wide("words"));
    assert!(new.formats.has(Format::Html) && !new.formats.has(Format::Png));
    assert_eq!((new.read)(Format::Html).unwrap(), b"<b>words</b>");
    let old = new.read;

    let long = "x".repeat(MAX_INLINE);
    put(&[(text, &wide(&format!("{long}\0")))]);
    let new = next();
    assert!(new.text.is_none() && new.formats.has(Format::Text));
    assert!((new.read)(Format::Text).unwrap() == wide(&long));
    assert!(matches!(old(Format::Html), Err(Error::Gone)));

    let paths = [PathBuf::from("C:\\Windows"), "C:\\ä\\b.txt".into()];
    put(&[(CF_HDROP.0.into(), &drop_list(&paths))]);
    let new = next();
    assert!(new.formats.has(Format::Files));
    assert_eq!(new.files, paths);

    // What password managers do.
    let secret = wide("secret\0");
    let names = names();
    for (mark, value) in [
        (names.exclude, [1u8, 0, 0, 0]),
        (names.exclude, [0; 4]),
        (names.history, [0; 4]),
        (names.cloud, [0; 4]),
    ] {
        put(&[(text, &secret), (mark, &value)]);
        let new = next();
        assert!(new.formats.is_empty() && new.text.is_none());
        assert!((new.read)(Format::Text).is_err());
    }
    put(&[(text, &wide("open\0")), (names.history, &[1, 0, 0, 0])]);
    assert_eq!(next().text.unwrap(), wide("open"));

    // What came from the other device is not sent back.
    put(&[(text, &wide("echo\0")), (names.ours, &[0; 4])]);
    thread::sleep(Duration::from_millis(200));
    assert!(copies.try_recv().is_err());
    let _ = board.quit().unwrap().join();
}

/// Many programs only promise their content, and deliver when somebody pastes.
#[test]
fn promised_content_is_fetched() {
    run_hidden("promised_content_is_fetched_hidden");
}

#[test]
#[ignore = "started by promised_content_is_fetched"]
fn promised_content_is_fetched_hidden() {
    if !is_hidden() {
        return;
    }
    let (copied, mut copies) = unbounded_channel();
    let board = Board::start(copied).unwrap();
    retry(|| copies.try_recv().ok());
    thread::spawn(promise);
    let new = retry(|| copies.try_recv().ok());
    let (html, rtf) = (number(Format::Html), number(Format::Rtf));
    assert!(new.formats.has(Format::Html) && new.formats.has(Format::Rtf));
    assert_eq!((new.read)(Format::Html).unwrap(), html.to_le_bytes());
    assert_eq!((new.read)(Format::Html).unwrap(), html.to_le_bytes());
    // Another program on this machine pastes the other one.
    // SAFETY: the clipboard is open.
    unsafe {
        retry(|| OpenClipboard(None).ok());
        GetClipboardData(rtf).unwrap();
        CloseClipboard().unwrap();
    }
    thread::sleep(Duration::from_millis(200));
    let newest = copies.try_recv();
    let newest = newest.unwrap_or(new);
    assert_eq!((newest.read)(Format::Rtf).unwrap(), rtf.to_le_bytes());
    let _ = board.quit().unwrap().join();
}

/// A program that promises two formats.
fn promise() {
    extern "system" fn deliver(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: Windows has opened the clipboard for us, and takes over the memory.
        unsafe {
            if message == WM_RENDERFORMAT {
                let block = GlobalAlloc(GMEM_MOVEABLE, 4).unwrap();
                GlobalLock(block).cast::<u32>().write(wparam.0 as u32);
                let _ = GlobalUnlock(block);
                SetClipboardData(wparam.0 as u32, Some(HANDLE(block.0))).unwrap();
                return LRESULT(0);
            }
            DefWindowProcW(window, message, wparam, lparam)
        }
    }
    // SAFETY: valid pointers and static names.
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(deliver),
            lpszClassName: w!("Promise"),
            ..Default::default()
        });
        let (style, parent) = (WINDOW_STYLE(0), Some(HWND_MESSAGE));
        let class = w!("Promise");
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            None,
            style,
            0,
            0,
            0,
            0,
            parent,
            None,
            None,
            None,
        )
        .unwrap();
        retry(|| OpenClipboard(Some(window)).ok());
        EmptyClipboard().unwrap();
        for format in [Format::Html, Format::Rtf] {
            // Without memory, it is a promise. This reports an error although it works.
            let _ = SetClipboardData(number(format), None);
        }
        CloseClipboard().unwrap();
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
}

/// Two boards cannot share one station, so the other device has only a pretended clipboard.
async fn offered_to_board() -> (Devices, End, Board, UnboundedSender<Copied>) {
    let devices = Devices::new().await;
    let host = devices.end(Role::Host, BOTH);
    let (copied, copies) = unbounded_channel();
    let board = Board::start(copied.clone()).unwrap();
    let show = board.remote();
    let connection = devices.viewer.clone();
    tokio::spawn(link::run(
        connection,
        Role::Viewer,
        BOTH,
        copies,
        move |o| {
            show.show(o);
        },
    ));
    (devices, host, board, copied)
}

#[test]
fn content_is_delivered_when_pasted() {
    run_hidden("content_is_delivered_when_pasted_hidden");
}

#[test]
#[ignore = "started by content_is_delivered_when_pasted"]
fn content_is_delivered_when_pasted_hidden() {
    if !is_hidden() {
        return;
    }
    put(&[]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (devices, mut host, board, _copied) = runtime.block_on(offered_to_board());
    // The empty clipboard of the viewer.
    let first = runtime.block_on(host.offer());
    assert!(first.offer.formats.is_empty());
    let text = number(Format::Text);

    host.copy(self::text("short"));
    retry(|| is_there(text).then_some(()));
    assert_eq!(paste_text().unwrap(), "short");

    let fetched = Arc::new(AtomicU32::new(0));
    let long = "long ".repeat(100_000);
    let read = {
        let (fetched, long) = (fetched.clone(), wide(&long));
        move |_| {
            fetched.fetch_add(1, Relaxed);
            Ok(long.clone())
        }
    };
    host.copy(Copied {
        read: Arc::new(read),
        ..copied(&[Format::Text, Format::Html])
    });
    retry(|| is_there(number(Format::Html)).then_some(()));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(fetched.load(Relaxed), 0, "nothing was pasted yet");
    assert!(paste_text().unwrap() == long);
    assert_eq!(fetched.load(Relaxed), 1);
    // None of that was a copy on this machine.
    runtime.block_on(host.hears_nothing());

    // Copied here: the other side hears of it, and ours is no longer offered.
    put(&[(text, &wide("local\0"))]);
    let back = runtime.block_on(host.offer());
    assert_eq!(back.offer.text.unwrap(), wide("local"));
    assert!(!is_there(names().ours));

    // Nothing to paste any more on the other side.
    host.copy(copied(&[Format::Html]));
    retry(|| is_there(number(Format::Html)).then_some(()));
    host.copy(copied(&[]));
    retry(|| (!is_there(number(Format::Html))).then_some(()));

    // Text that has arrived outlives the connection, the rest does not.
    host.copy(self::text("stays"));
    retry(|| is_there(text).then_some(()));
    devices.host.close(0u32.into(), b"");
    board.quit().unwrap().join().unwrap();
    assert_eq!(paste_text().unwrap(), "stays");
}

/// The other device copies a folder, and Explorer's own code pastes it in another process.
#[test]
fn explorer_pastes_files_and_folders() {
    run_hidden("explorer_pastes_files_and_folders_hidden");
}

#[test]
#[ignore = "started by explorer_pastes_files_and_folders"]
fn explorer_pastes_files_and_folders_hidden() {
    if !is_hidden() {
        return;
    }
    let folder = Folder::new();
    folder.write("from\\Reise\\groß.bin", &noise(20_000_001));
    folder.write("from\\Reise\\tief\\tiefer\\leer.txt", b"");
    for index in 0..50 {
        folder.write(&format!("from\\Reise\\tief\\{index}.txt"), &noise(index));
    }
    fs::create_dir(folder.0.join("from\\Reise\\nichts")).unwrap();
    let single = folder.write("from\\einzeln.txt", b"one");
    fs::create_dir(folder.0.join("to")).unwrap();

    put(&[]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_devices, host, board, _copied) = runtime.block_on(offered_to_board());
    host.copy(files(&[folder.0.join("from\\Reise"), single]));
    retry(|| is_there(names().descriptor).then_some(()));
    let start = Instant::now();
    // It starts where this process is.
    let paste = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::shell::paste_like_explorer"])
        .args(["--ignored", "--nocapture"])
        .env(PASTE_INTO, folder.0.join("to"))
        .output()
        .unwrap();
    println!("{}", String::from_utf8_lossy(&paste.stdout));
    println!("{}", String::from_utf8_lossy(&paste.stderr));
    assert!(paste.status.success());
    println!("pasted in {:?}", start.elapsed());
    assert_eq!(tree(&folder.0.join("to")), tree(&folder.0.join("from")));
    let times = |path: &str| {
        let meta = fs::metadata(folder.0.join(path).join("Reise\\groß.bin"));
        meta.unwrap().modified().unwrap()
    };
    assert_eq!(times("from"), times("to"));
    let _ = board.quit().unwrap().join();
}

#[test]
#[ignore = "started by explorer_pastes_files_and_folders"]
fn paste_like_explorer() {
    let Some(into) = std::env::var_os(PASTE_INTO) else {
        return;
    };
    assert!(is_hidden());
    // SAFETY: OLE is initialized on this thread, and all pointers are valid locals.
    unsafe {
        OleInitialize(None).unwrap();
        let data = OleGetClipboard().unwrap();
        // Without this, Explorer's window would freeze until everything has arrived.
        let background: IDataObjectAsyncCapability = data.cast().unwrap();
        let into = HSTRING::from(into.as_os_str());
        let item: IShellItem = SHCreateItemFromParsingName(&into, None::<&IBindCtx>).unwrap();
        let target: IDropTarget = item
            .BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)
            .unwrap();
        let mut effect: DROPEFFECT = DROPEFFECT_COPY;
        let (keys, at) = (MODIFIERKEYS_FLAGS(MK_LBUTTON.0), POINTL::default());
        target.DragEnter(&data, keys, at, &mut effect).unwrap();
        assert_eq!(effect, DROPEFFECT_COPY, "Explorer does not want it");
        target.Drop(&data, keys, at, &mut effect).unwrap();
        // Wait for work in the background.
        let start = Instant::now();
        let busy = || background.InOperation().unwrap().as_bool();
        assert!(busy(), "Explorer did not use it");
        while busy() || start.elapsed() < Duration::from_millis(500) {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            assert!(start.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(5));
        }
    }
}
