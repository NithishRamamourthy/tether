//! Plain message boxes, and asking Windows for administrator rights.

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, GetExitCodeProcess, INFINITE, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

const TITLE: PCWSTR = w!("Tether");

fn show(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: strings that outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), TITLE, style | MB_SETFOREGROUND) }
}

pub fn tell(text: &str) {
    show(text, MB_OK | MB_ICONINFORMATION);
}

pub fn warn(text: &str) {
    show(text, MB_OK | MB_ICONWARNING);
}

/// "No" is what Enter chooses. `None` stands for Cancel.
pub fn ask(text: &str) -> Option<bool> {
    match show(text, MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2) {
        IDYES => Some(true),
        IDNO => Some(false),
        _ => None,
    }
}

/// "Cancel" is what Enter chooses.
pub fn confirm(text: &str) -> bool {
    show(text, MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) == IDOK
}

/// Closes a message box from another thread.
#[derive(Clone, Default)]
pub struct Closer {
    window: Arc<AtomicIsize>,
    closed: Arc<AtomicBool>,
}

impl Closer {
    pub fn close(&self) {
        let window = self.window.load(SeqCst);
        if window != 0 && !self.is_closed() {
            // SAFETY: a plain call. Windows checks the handle.
            let _ =
                unsafe { PostMessageW(Some(HWND(window as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    /// There is no box to close any more.
    pub fn is_over(&self) {
        self.closed.store(true, SeqCst);
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(SeqCst)
    }
}

thread_local! {
    /// The message box, and whether it could be hidden from other programs.
    static SECRET: Cell<Option<(isize, bool)>> = const { Cell::new(None) };
}

/// Shows something that no other program may read. From one with administrator rights, normal
/// programs cannot read a window's text or press its buttons, and this keeps it out of
/// screenshots too. It is therefore black for someone who views this screen from afar.
pub fn show_secret(text: &str, closer: &Closer) -> Result<()> {
    unsafe extern "system" fn hide(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HCBT_ACTIVATE as i32 && SECRET.get().is_none() {
            let window = HWND(wparam.0 as _);
            // SAFETY: the window is about to be shown by this thread, and still invisible.
            let hidden = unsafe {
                SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE)
                    .or_else(|_| SetWindowDisplayAffinity(window, WDA_MONITOR))
            }
            .is_ok();
            SECRET.set(Some((window.0 as isize, hidden)));
            if !hidden {
                // SAFETY: passes on nothing. Anything but zero keeps the box from being shown in
                // front, and the message ends it.
                unsafe {
                    let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(1);
            }
            WINDOW.with_borrow(|store| {
                if let Some(store) = store {
                    store.store(window.0 as isize, SeqCst);
                }
            });
        }
        // SAFETY: passes on what Windows gave us.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
    thread_local! {
        static WINDOW: std::cell::RefCell<Option<Arc<AtomicIsize>>> =
            const { std::cell::RefCell::new(None) };
    }
    SECRET.set(None);
    WINDOW.set(Some(closer.window.clone()));
    // SAFETY: a static procedure for this thread only, removed below.
    let hook = unsafe { SetWindowsHookExW(WH_CBT, Some(hide), None, GetCurrentThreadId()) }?;
    show(text, MB_OK | MB_TOPMOST);
    closer.closed.store(true, SeqCst);
    // SAFETY: our own hook, removed once.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
    WINDOW.set(None);
    match SECRET.get() {
        Some((_, true)) => Ok(()),
        _ => Err(Error::from_thread()),
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// The person said no to Windows' question.
    Refused,
    /// The program has shown the reason itself.
    Failed,
}

/// Runs a program with administrator rights, after Windows has asked, and waits for it.
pub fn as_administrator(program: &Path, arguments: &str) -> Result<Outcome> {
    let program = HSTRING::from(program);
    let arguments = HSTRING::from(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let mut code = 1;
    // SAFETY: the structure states its size, and its strings outlive the call. The process
    // handle is ours, and is closed once.
    unsafe {
        // The shell wants COM. If it is there already, all the better.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        match ShellExecuteExW(&mut info) {
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(Outcome::Refused),
            other => other?,
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let result = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        result?;
    }
    Ok(if code == 0 {
        Outcome::Done
    } else {
        Outcome::Failed
    })
}
