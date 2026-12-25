//! The thread that watches Windows' clipboard, and offers there what the other side copied.

use crate::link::{Copied, Offered};
use crate::object::DataObject;
use crate::read::{self, Seen};
use crate::wire::{Format, Offer};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, GetClipboardOwner, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{
    OleFlushClipboard, OleInitialize, OleSetClipboard, OleUninitialize,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("TetherClipboard");
/// There is something in the channel. The numbers below `WM_APP` belong to Windows.
const WM_COMMANDS: u32 = WM_APP + 1;
const TRIES: u32 = 20;
const TRY_AGAIN: Duration = Duration::from_millis(10);

thread_local! {
    /// The clipboard has changed. The window procedure can run while we wait inside Windows, so
    /// it does no more than leave this note.
    static CHANGED: Cell<bool> = const { Cell::new(false) };
}

enum Command {
    Show(Offered),
    Quit,
}

pub struct Board {
    remote: BoardRemote,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct BoardRemote {
    commands: Sender<Command>,
    /// Zero until there is one.
    window: Arc<AtomicIsize>,
}

impl BoardRemote {
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
        let window = HWND(self.window.load(SeqCst) as _);
        if !window.is_invalid() {
            // SAFETY: a message without pointers. If the window is gone, so is the thread.
            let _ = unsafe { PostMessageW(Some(window), WM_COMMANDS, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Offers this on the clipboard, or takes back what was offered if it is empty.
    pub fn show(&self, offered: Offered) {
        self.send(Command::Show(offered));
    }
}

impl Board {
    pub fn start(copied: UnboundedSender<Copied>) -> std::io::Result<Self> {
        let (commands, receiver) = channel();
        let window = Arc::new(AtomicIsize::new(0));
        let thread = thread::Builder::new().name("clipboard".into()).spawn({
            let window = window.clone();
            // If it fails, `copied` is dropped, which ends the link.
            move || {
                let _ = run(&receiver, &window, &copied);
            }
        })?;
        Ok(Self {
            remote: BoardRemote { commands, window },
            thread: Some(thread),
        })
    }

    pub fn remote(&self) -> BoardRemote {
        self.remote.clone()
    }

    /// Takes back what was offered. Returns the thread, to wait for that.
    pub fn quit(mut self) -> Option<JoinHandle<()>> {
        self.thread.take()
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.remote.send(Command::Quit);
    }
}

struct Ole;

impl Ole {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: undone by `drop` on the same thread.
        unsafe { OleInitialize(None)? };
        Ok(Self)
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        // SAFETY: matches the call in `new`.
        unsafe { OleUninitialize() };
    }
}

struct Window(HWND);

impl Window {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: the class name and procedure are static, and all pointers are valid locals.
        // Registering the class a second time fails harmlessly.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_procedure),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            });
            let handle = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )?;
            let window = Self(handle);
            AddClipboardFormatListener(handle)?;
            Ok(window)
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: created on this thread.
        unsafe {
            let _ = RemoveClipboardFormatListener(self.0);
            let _ = DestroyWindow(self.0);
        }
    }
}

extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_CLIPBOARDUPDATE {
        CHANGED.set(true);
        return LRESULT(0);
    }
    // SAFETY: passes on what Windows gave us.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn run(
    commands: &Receiver<Command>,
    handle: &AtomicIsize,
    copied: &UnboundedSender<Copied>,
) -> windows::core::Result<()> {
    let _ole = Ole::new()?;
    let window = Window::new()?;
    handle.store(window.0.0 as isize, SeqCst);
    let seen = Seen::default();
    let mut shown: Option<Offered> = None;
    let mut first = true;
    loop {
        // Look before showing anything, or a copy made just now would be missed.
        if CHANGED.take() || first {
            if let Some(new) = read::look(&seen, first)
                && copied.send(new).is_err()
            {
                break;
            }
            first = false;
        }
        match commands.try_recv() {
            Ok(Command::Show(offered)) if offered.offer.formats.is_empty() => {
                take_back(shown.take());
            }
            Ok(Command::Show(offered)) => {
                // If it fails, the clipboard keeps what it has.
                if put(Some(&DataObject::new(offered.clone()).into())).is_ok() {
                    shown = Some(offered);
                }
            }
            Ok(Command::Quit) | Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {
                let mut message = MSG::default();
                // SAFETY: a valid place for the message.
                unsafe {
                    if GetMessageW(&mut message, None, 0, 0).0 <= 0 {
                        break;
                    }
                    DispatchMessageW(&message);
                }
            }
        }
    }
    take_back(shown);
    Ok(())
}

fn put(object: Option<&IDataObject>) -> windows::core::Result<()> {
    let mut tries = 0;
    loop {
        // SAFETY: OLE is initialized on this thread, which goes on handling messages.
        match unsafe { OleSetClipboard(object) } {
            Err(_) if tries < TRIES => tries += 1,
            result => return result,
        }
        thread::sleep(TRY_AGAIN);
    }
}

fn is_ours() -> bool {
    // SAFETY: plain calls without pointers.
    unsafe {
        GetClipboardOwner()
            .is_ok_and(|owner| GetWindowThreadProcessId(owner, None) == GetCurrentThreadId())
    }
}

/// Empties the clipboard, if what we put there is still on it. Text that has arrived may stay.
fn take_back(shown: Option<Offered>) {
    let Some(shown) = shown.filter(|_| is_ours()) else {
        return;
    };
    if shown.offer.text.is_none() {
        let _ = put(None);
        return;
    }
    let text = Offered {
        offer: Offer {
            formats: [Format::Text].into_iter().collect(),
            ..shown.offer
        },
        remote: shown.remote,
    };
    if put(Some(&DataObject::new(text).into())).is_ok() {
        // SAFETY: OLE is initialized. Copies the text, so that it outlives this thread.
        let _ = unsafe { OleFlushClipboard() };
    }
}
