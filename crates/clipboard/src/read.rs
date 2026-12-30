//! Reads Windows' clipboard.

use crate::link::{Copied, Finish};
use crate::wire::{Format, Formats, MAX_CONTENT, MAX_INLINE};
use crate::{Error, Result};
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::thread::sleep;
use std::time::Duration;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_DIB, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_MOVE,
};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::Win32::UI::Shell::{
    CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, CFSTR_PREFERREDDROPEFFECT, DragQueryFileW,
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, HDROP,
    SHFILEOPSTRUCTW, SHFileOperationW,
};
use windows::core::{PCWSTR, w};

/// Other programs hold the clipboard for moments only.
const TRIES: u32 = 20;
const TRY_AGAIN: Duration = Duration::from_millis(10);
/// More files than anyone selects.
const MAX_FILES: u32 = 100_000;

/// The numbers that Windows has given to formats with a name.
pub struct Names {
    html: u32,
    rtf: u32,
    png: u32,
    pub descriptor: u32,
    pub contents: u32,
    pub effect: u32,
    /// On everything that we put on the clipboard, so that it is never sent back.
    pub ours: u32,
    /// Its presence alone keeps content away from clipboard managers.
    pub exclude: u32,
    /// These two do so if they hold a zero.
    pub history: u32,
    pub cloud: u32,
}

pub fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        // SAFETY: only called with static strings.
        let register = |name: PCWSTR| unsafe { RegisterClipboardFormatW(name) };
        Names {
            html: register(w!("HTML Format")),
            rtf: register(w!("Rich Text Format")),
            png: register(w!("PNG")),
            descriptor: register(CFSTR_FILEDESCRIPTORW),
            contents: register(CFSTR_FILECONTENTS),
            effect: register(CFSTR_PREFERREDDROPEFFECT),
            ours: register(w!("Tether from the other device")),
            exclude: register(w!("ExcludeClipboardContentFromMonitorProcessing")),
            history: register(w!("CanIncludeInClipboardHistory")),
            cloud: register(w!("CanUploadToCloudClipboard")),
        }
    })
}

/// Windows' number for a format.
pub fn number(format: Format) -> u32 {
    match format {
        Format::Text => CF_UNICODETEXT.0.into(),
        Format::Html => names().html,
        Format::Rtf => names().rtf,
        Format::Png => names().png,
        Format::Dib => CF_DIB.0.into(),
        Format::Files => CF_HDROP.0.into(),
    }
}

/// The state of the clipboard that was looked at last. Changes with each copy, but also when a
/// program delivers content that it had only promised.
pub type Seen = Arc<AtomicU32>;

/// Nobody else can change the clipboard while this exists.
struct Open;

impl Open {
    fn new() -> Result<Self> {
        let mut tries = 0;
        loop {
            // SAFETY: a plain call. Closed again by `drop`.
            match unsafe { OpenClipboard(None) } {
                Ok(()) => return Ok(Self),
                Err(error) if tries == TRIES => return Err(error.into()),
                Err(_) => tries += 1,
            }
            sleep(TRY_AGAIN);
        }
    }

    fn has(&self, format: u32) -> bool {
        // SAFETY: a plain call.
        unsafe { IsClipboardFormatAvailable(format) }.is_ok()
    }

    fn bytes(&self, format: u32) -> Result<Vec<u8>> {
        // SAFETY: the clipboard is open. The memory belongs to it, and stays valid and unchanged
        // until it is closed; `GlobalSize` tells how much there is.
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format)?.0);
            let size = GlobalSize(memory);
            if size as u64 > MAX_CONTENT {
                return Err(Error::TooBig);
            }
            let start = GlobalLock(memory).cast::<u8>();
            if start.is_null() {
                return Err(Error::Failed);
            }
            let bytes = std::slice::from_raw_parts(start, size).to_vec();
            let _ = GlobalUnlock(memory);
            Ok(bytes)
        }
    }

    fn content(&self, format: Format) -> Result<Vec<u8>> {
        let mut bytes = self.bytes(number(format))?;
        if format == Format::Text {
            // The memory is often larger than the text.
            let (units, _) = bytes.as_chunks::<2>();
            let end = units.iter().position(|unit| *unit == [0, 0]);
            let len = end.unwrap_or(units.len()) * 2;
            bytes.truncate(len);
        }
        Ok(bytes)
    }

    /// Password managers mark what they copy, for everything that watches the clipboard.
    fn is_private(&self) -> bool {
        let refused = |format| {
            let zero = |bytes: Vec<u8>| bytes.iter().take(4).all(|b| *b == 0);
            self.has(format) && self.bytes(format).map_or(true, zero)
        };
        let names = names();
        self.has(names.exclude) || refused(names.history) || refused(names.cloud)
    }

    fn files(&self) -> Result<Vec<PathBuf>> {
        // SAFETY: the clipboard is open and this format always holds a list of files. The buffer
        // has room for the name and the zero after it.
        unsafe {
            let list = HDROP(GetClipboardData(CF_HDROP.0.into())?.0);
            let count = DragQueryFileW(list, u32::MAX, None);
            if count > MAX_FILES {
                return Err(Error::TooBig);
            }
            let path = |index| {
                let len = DragQueryFileW(list, index, None) as usize;
                let mut path = vec![0; len + 1];
                DragQueryFileW(list, index, Some(&mut path));
                String::from_utf16(&path[..len])
                    .map(PathBuf::from)
                    .map_err(|_| Error::Failed)
            };
            (0..count).map(path).collect()
        }
    }

    fn sequence(&self) -> u32 {
        sequence()
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: we have opened it.
        let _ = unsafe { CloseClipboard() };
    }
}

fn sequence() -> u32 {
    // SAFETY: a plain call.
    unsafe { GetClipboardSequenceNumber() }
}

fn nothing() -> Copied {
    Copied {
        formats: Formats::default(),
        text: None,
        files: Vec::new(),
        cut: None,
        read: Arc::new(|_| Err(Error::Gone)),
    }
}

/// Returns what was copied since the last look. What must not leave this machine counts as
/// nothing, and what came from the other device is not reported at all, unless this is the
/// `first` look.
pub fn look(seen: &Seen, first: bool) -> Option<Copied> {
    if !first && sequence() == seen.load(SeqCst) {
        return None;
    }
    // If it stays closed to us, the other side must at least not keep the old offer.
    let Ok(open) = Open::new() else {
        return Some(nothing());
    };
    if !first && open.sequence() == seen.load(SeqCst) {
        return None;
    }
    seen.store(open.sequence(), SeqCst);
    if open.has(names().ours) {
        return first.then(nothing);
    }
    let copied = describe(&open, seen).unwrap_or_else(|_| nothing());
    // Looking may have made a program deliver.
    seen.store(open.sequence(), SeqCst);
    Some(copied)
}

/// Set where nobody can know whether the files have really arrived.
pub static ONLY_COPY: AtomicBool = AtomicBool::new(false);

fn is_cut(open: &Open) -> bool {
    let effect = open.bytes(names().effect).unwrap_or_default();
    let effect = effect
        .first_chunk()
        .map_or(0, |bytes| u32::from_le_bytes(*bytes));
    // Explorer allows both after a copy.
    effect & (DROPEFFECT_MOVE.0 | DROPEFFECT_COPY.0) == DROPEFFECT_MOVE.0 && !ONLY_COPY.load(SeqCst)
}

/// Puts the files into the recycle bin and empties the clipboard, if it still has this `copy`.
fn clear_away(copy: u32) -> Finish {
    Arc::new(move |files| {
        // Other places have no recycle bin, and a mistake there could not be undone.
        if !files.iter().all(|file| is_on_own_disk(file)) {
            return;
        }
        let mut list: Vec<u16> = Vec::new();
        for file in files {
            list.extend(file.as_os_str().encode_wide().chain([0]));
        }
        list.push(0);
        let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT;
        let mut work = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(list.as_ptr()),
            fFlags: flags.0 as u16,
            ..Default::default()
        };
        // SAFETY: a list of names that ends with an empty one, and outlives the call.
        unsafe { SHFileOperationW(&mut work) };
        if let Ok(open) = Open::new()
            && open.sequence() == copy
        {
            // SAFETY: the clipboard is open.
            let _ = unsafe { EmptyClipboard() };
        }
    })
}

fn is_on_own_disk(file: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = file.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter.into(), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: a string that ends with a zero.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

fn describe(open: &Open, seen: &Seen) -> Result<Copied> {
    if open.is_private() {
        return Ok(nothing());
    }
    if open.has(number(Format::Files)) {
        let files = open.files()?;
        if files.is_empty() {
            return Ok(nothing());
        }
        return Ok(Copied {
            formats: [Format::Files].into_iter().collect(),
            files,
            cut: is_cut(open).then(|| clear_away(open.sequence())),
            ..nothing()
        });
    }
    let all = Format::ALL.into_iter();
    let formats: Formats = all.filter(|f| open.has(number(*f))).collect();
    let text = if formats.has(Format::Text) {
        Some(open.content(Format::Text)?).filter(|text| text.len() <= MAX_INLINE)
    } else {
        None
    };
    let seen = seen.clone();
    // The number may still rise while the clipboard is open.
    let copy = Arc::new(AtomicU32::new(open.sequence()));
    let read = move |format| {
        let open = Open::new()?;
        // Either this copy, or the same after a delivery that `look` has seen.
        if open.sequence() != copy.load(SeqCst) {
            return Err(Error::Gone);
        }
        let content = open.content(format);
        let now = open.sequence();
        copy.store(now, SeqCst);
        seen.store(now, SeqCst);
        content
    };
    Ok(Copied {
        formats,
        text,
        files: Vec::new(),
        cut: None,
        read: Arc::new(read),
    })
}
