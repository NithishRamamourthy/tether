//! What Windows gets when somebody pastes. It fetches the content only then.
//!
//! Explorer calls this from its own background thread, and Windows passes that on to one of its
//! threads here, which works because the objects are agile. Older ways of pasting come through
//! the board's thread. Either may wait for the network, but the link limits for how long, and
//! ends the wait when the connection is lost.

use crate::link::{Download, Offered, Remote};
use crate::read::{names, number};
use crate::wire::{Entry, Format, MAX_CONTENT, MAX_LISTING, Wanted, parse_listing};
use crate::{Error, Result};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DV_E_FORMATETC, DV_E_LINDEX, DV_E_TYMED, E_NOTIMPL, E_POINTER,
    ERROR_CONNECTION_ABORTED, FILETIME, GlobalFree, OLE_E_ADVISENOTSUPPORTED, S_FALSE, S_OK,
    STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION, STG_E_READFAULT,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl,
    IEnumFORMATETC, IEnumSTATDATA, ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE,
    STATFLAG, STATSTG, STGC, STGMEDIUM, STGMEDIUM_0, STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR,
    STREAM_SEEK_END, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::DROPEFFECT_COPY;
use windows::Win32::UI::Shell::{
    FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FD_UNICODE, FD_WRITESTIME, FILEDESCRIPTORW,
    IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl, SHCreateStdEnumFmtEtc,
};
use windows::core::{BOOL, HRESULT, Ref, implement};

/// A program asks for the list several times during one paste, and then for files by their place
/// in it. A later paste gets a new list, since the files may have changed.
const SAME_PASTE: Duration = Duration::from_secs(5);
const COPY_CHUNK: usize = 256 * 1024;

/// What the program that pastes is told.
fn code(error: Error) -> windows::core::Error {
    match error {
        Error::Windows(error) => error,
        Error::Lost | Error::Gone => ERROR_CONNECTION_ABORTED.to_hresult().into(),
        _ => STG_E_READFAULT.into(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
struct List {
    number: u32,
    entries: Arc<Vec<Entry>>,
}

#[implement(IDataObject, IDataObjectAsyncCapability)]
pub struct DataObject {
    offered: Offered,
    /// With the time of its last use.
    list: Mutex<Option<(List, Instant)>>,
    asynchronous: AtomicBool,
    in_operation: AtomicBool,
}

impl DataObject {
    pub fn new(offered: Offered) -> Self {
        Self {
            offered,
            list: Mutex::default(),
            asynchronous: AtomicBool::new(true),
            in_operation: AtomicBool::new(false),
        }
    }

    /// Windows' numbers of all formats, and how each is delivered.
    fn formats(&self) -> Vec<(u32, u32)> {
        let names = names();
        let memory = TYMED_HGLOBAL.0 as u32;
        let offer = &self.offered.offer;
        let mut all = Vec::new();
        if offer.formats.has(Format::Files) {
            all.push((names.descriptor, memory));
            all.push((names.contents, TYMED_ISTREAM.0 as u32));
            all.push((names.effect, memory));
        }
        for format in Format::ALL {
            if format != Format::Files && offer.formats.has(format) {
                all.push((number(format), memory));
            }
        }
        // Clipboard managers would fetch everything at once, and store it.
        for format in [names.ours, names.exclude, names.history, names.cloud] {
            all.push((format, memory));
        }
        all
    }

    fn check(&self, format: &FORMATETC) -> HRESULT {
        let wanted = u32::from(format.cfFormat);
        match self.formats().into_iter().find(|(f, _)| *f == wanted) {
            _ if format.dwAspect != DVASPECT_CONTENT.0 => DV_E_FORMATETC,
            None => DV_E_FORMATETC,
            Some((_, delivered)) if format.tymed & delivered == 0 => DV_E_TYMED,
            Some(_) => S_OK,
        }
    }

    fn content(&self, format: Format) -> Result<Vec<u8>> {
        let Offered { offer, remote } = &self.offered;
        let mut bytes = match &offer.text {
            Some(text) if format == Format::Text => text.clone(),
            _ => remote
                .fetch(offer.id, Wanted::Content(format))
                .read_all(MAX_CONTENT)?,
        };
        match format {
            Format::Text => bytes.extend([0, 0]),
            Format::Dib if !is_whole_picture(&bytes) => return Err(Error::Protocol),
            _ => {}
        }
        Ok(bytes)
    }

    fn list(&self, fresh: bool) -> Result<List> {
        let mut list = lock(&self.list);
        if let Some((list, used)) = &mut *list
            && (!fresh || used.elapsed() < SAME_PASTE)
        {
            *used = Instant::now();
            return Ok(list.clone());
        }
        let Offered { offer, remote } = &self.offered;
        let bytes = remote
            .fetch(offer.id, Wanted::Listing)
            .read_all(MAX_LISTING)?;
        let (number, entries) = parse_listing(&bytes)?;
        let new = List {
            number,
            entries: Arc::new(entries),
        };
        *list = Some((new.clone(), Instant::now()));
        Ok(new)
    }

    fn file(&self, index: i32) -> Result<IStream> {
        // A program that asks for a file without having asked for the list has old numbers.
        let list = self.list(false)?;
        let entry = usize::try_from(index)
            .ok()
            .and_then(|index| list.entries.get(index))
            .filter(|entry| !entry.folder)
            .ok_or(Error::Windows(DV_E_LINDEX.into()))?;
        let stream = FileStream {
            remote: self.offered.remote.clone(),
            offer: self.offered.offer.id,
            listing: list.number,
            index: index as u32,
            size: entry.size,
            state: Mutex::default(),
        };
        Ok(stream.into())
    }
}

/// Others will trust the sizes in this header.
fn is_whole_picture(bytes: &[u8]) -> bool {
    let number = |at: usize| {
        let bytes = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let half = |at: usize| Some(number(at)? & 0xffff);
    let check = || {
        let header = u64::from(number(0)?);
        let width = u64::from(number(4)?);
        let height = u64::from((number(8)? as i32).unsigned_abs());
        let (bits, compression) = (u64::from(half(14)?), number(16)?);
        let colors = u64::from(number(32)?);
        // Only plain ones: BI_RGB and BI_BITFIELDS.
        let known = (40..=124).contains(&header)
            && matches!(bits, 1 | 4 | 8 | 16 | 24 | 32)
            && matches!(compression, 0 | 3)
            && (1..=65_535).contains(&width)
            && (1..=65_535).contains(&height)
            && colors <= 256;
        let palette = match (bits, colors) {
            (1..=8, 0) => 4 << bits,
            _ => colors * 4,
        };
        let masks = if compression == 3 && header == 40 {
            12
        } else {
            0
        };
        let row = (width * bits).div_ceil(32) * 4;
        Some(known && header + masks + palette + row * height <= bytes.len() as u64)
    };
    check().unwrap_or(false)
}

fn descriptors(entries: &[Entry]) -> Vec<u8> {
    let mut all = Vec::with_capacity(4 + entries.len() * size_of::<FILEDESCRIPTORW>());
    all.extend((entries.len() as u32).to_le_bytes());
    for entry in entries {
        let flags = FD_ATTRIBUTES.0 | FD_WRITESTIME.0 | FD_PROGRESSUI.0 | FD_UNICODE.0;
        let mut one = FILEDESCRIPTORW {
            dwFlags: flags as u32,
            dwFileAttributes: FILE_ATTRIBUTE_DIRECTORY.0,
            ftLastWriteTime: FILETIME {
                dwLowDateTime: entry.modified as u32,
                dwHighDateTime: (entry.modified >> 32) as u32,
            },
            ..Default::default()
        };
        if !entry.folder {
            one.dwFlags |= FD_FILESIZE.0 as u32;
            one.dwFileAttributes = FILE_ATTRIBUTE_NORMAL.0;
            one.nFileSizeHigh = (entry.size >> 32) as u32;
            one.nFileSizeLow = entry.size as u32;
        }
        // Never longer than 259, which `names` makes sure of.
        let mut name = [0; 260];
        for (to, from) in name.iter_mut().take(259).zip(entry.path.encode_utf16()) {
            *to = from;
        }
        one.cFileName = name;
        // SAFETY: plain numbers without gaps, since the structure is packed.
        all.extend(unsafe {
            std::slice::from_raw_parts((&raw const one).cast::<u8>(), size_of_val(&one))
        });
    }
    all
}

fn memory(bytes: &[u8]) -> Result<STGMEDIUM> {
    // SAFETY: the block has room for all bytes. It is freed here if something goes wrong, and
    // otherwise by whoever gets it.
    let block = unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let start = GlobalLock(block).cast::<u8>();
        if start.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(Error::Failed);
        }
        start.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        let _ = GlobalUnlock(block);
        block
    };
    Ok(STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: block },
        pUnkForRelease: ManuallyDrop::new(None),
    })
}

impl IDataObject_Impl for DataObject_Impl {
    fn GetData(&self, format: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        // SAFETY: the caller passes a valid pointer or none.
        let format = unsafe { format.as_ref() }.ok_or(E_POINTER)?;
        self.check(format).ok()?;
        let wanted = u32::from(format.cfFormat);
        let names = names();
        let result = if wanted == names.contents {
            self.file(format.lindex).map(|stream| STGMEDIUM {
                tymed: TYMED_ISTREAM.0 as u32,
                u: STGMEDIUM_0 {
                    pstm: ManuallyDrop::new(Some(stream)),
                },
                pUnkForRelease: ManuallyDrop::new(None),
            })
        } else if wanted == names.descriptor {
            self.list(true)
                .and_then(|list| memory(&descriptors(&list.entries)))
        } else if wanted == names.effect {
            memory(&DROPEFFECT_COPY.0.to_le_bytes())
        } else if let Some(format) = Format::ALL.into_iter().find(|f| number(*f) == wanted) {
            self.content(format).and_then(|bytes| memory(&bytes))
        } else {
            // One of the marks. For those that have a value, zero means no.
            memory(&[0; 4])
        };
        result.map_err(code)
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
        // SAFETY: the caller passes a valid pointer or none.
        match unsafe { format.as_ref() } {
            Some(format) => self.check(format),
            None => E_POINTER,
        }
    }

    fn GetCanonicalFormatEtc(&self, from: *const FORMATETC, to: *mut FORMATETC) -> HRESULT {
        // SAFETY: the caller passes valid pointers or none.
        unsafe {
            if from.is_null() || to.is_null() {
                return E_POINTER;
            }
            to.write(from.read());
            (*to).ptd = std::ptr::null_mut();
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        _: *const FORMATETC,
        _: *const STGMEDIUM,
        _: BOOL,
    ) -> windows::core::Result<()> {
        // Explorer reports here what it did with the files, which changes nothing for us.
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> windows::core::Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let all: Vec<_> = self
            .formats()
            .into_iter()
            .map(|(format, tymed)| FORMATETC {
                cfFormat: format as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed,
            })
            .collect();
        // SAFETY: a valid list, which is copied.
        unsafe { SHCreateStdEnumFmtEtc(&all) }
    }

    fn DAdvise(
        &self,
        _: *const FORMATETC,
        _: u32,
        _: Ref<IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> windows::core::Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Tells Explorer that it may copy in the background instead of freezing its window.
impl IDataObjectAsyncCapability_Impl for DataObject_Impl {
    fn SetAsyncMode(&self, on: BOOL) -> windows::core::Result<()> {
        self.asynchronous.store(on.as_bool(), Relaxed);
        Ok(())
    }

    fn GetAsyncMode(&self) -> windows::core::Result<BOOL> {
        Ok(self.asynchronous.load(Relaxed).into())
    }

    fn StartOperation(&self, _: Ref<IBindCtx>) -> windows::core::Result<()> {
        self.in_operation.store(true, Relaxed);
        Ok(())
    }

    fn InOperation(&self) -> windows::core::Result<BOOL> {
        Ok(self.in_operation.load(Relaxed).into())
    }

    fn EndOperation(&self, _: HRESULT, _: Ref<IBindCtx>, _: u32) -> windows::core::Result<()> {
        self.in_operation.store(false, Relaxed);
        Ok(())
    }
}

/// One file. Asks for its content when it is first read.
#[implement(IStream)]
struct FileStream {
    remote: Remote,
    offer: u64,
    listing: u32,
    index: u32,
    size: u64,
    state: Mutex<Position>,
}

#[derive(Default)]
struct Position {
    at: u64,
    /// Delivers from `at` on.
    download: Option<Download>,
}

impl FileStream {
    fn read(&self, out: &mut [u8]) -> Result<usize> {
        let mut state = lock(&self.state);
        let left = self.size.saturating_sub(state.at);
        if left == 0 || out.is_empty() {
            return Ok(0);
        }
        let mut download = match state.download.take() {
            Some(download) => download,
            None => {
                let wanted = Wanted::File {
                    listing: self.listing,
                    index: self.index,
                    offset: state.at,
                };
                let mut download = self.remote.fetch(self.offer, wanted);
                if download.left()? != left {
                    return Err(Error::Protocol);
                }
                download
            }
        };
        let len = download.read(out)?;
        state.at += len as u64;
        // At the end it is no longer needed, and after an error the next read asks again.
        if state.at < self.size {
            state.download = Some(download);
        }
        Ok(len)
    }

    fn seek(&self, offset: i64, origin: STREAM_SEEK) -> Result<u64> {
        let mut state = lock(&self.state);
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => state.at,
            STREAM_SEEK_END => self.size,
            _ => return Err(Error::Windows(STG_E_INVALIDFUNCTION.into())),
        };
        let at = base
            .checked_add_signed(offset)
            .ok_or(Error::Windows(STG_E_INVALIDFUNCTION.into()))?;
        if at != state.at {
            *state = Position { at, download: None };
        }
        Ok(at)
    }
}

impl ISequentialStream_Impl for FileStream_Impl {
    fn Read(&self, out: *mut c_void, len: u32, read: *mut u32) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: the caller has room for `len` bytes, which are zeroed before they become a
        // slice, and `read` is valid or null.
        unsafe {
            out.cast::<u8>().write_bytes(0, len as usize);
            let out = std::slice::from_raw_parts_mut(out.cast::<u8>(), len as usize);
            let result = self.read(out);
            if let Some(read) = read.as_mut() {
                *read = result.as_ref().map_or(0, |len| *len as u32);
            }
            match result {
                Ok(done) if done < len as usize => S_FALSE,
                Ok(_) => S_OK,
                Err(error) => code(error).code(),
            }
        }
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for FileStream_Impl {
    fn Seek(&self, offset: i64, origin: STREAM_SEEK, new: *mut u64) -> windows::core::Result<()> {
        let at = self.seek(offset, origin).map_err(code)?;
        // SAFETY: valid or null.
        if let Some(new) = unsafe { new.as_mut() } {
            *new = at;
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> windows::core::Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(
        &self,
        to: Ref<IStream>,
        len: u64,
        read: *mut u64,
        written: *mut u64,
    ) -> windows::core::Result<()> {
        let to = to.ok()?;
        let mut chunk = vec![0; COPY_CHUNK];
        let mut done = 0;
        while done < len {
            let most = usize::try_from(len - done).map_or(COPY_CHUNK, |l| l.min(COPY_CHUNK));
            let got = self.read(&mut chunk[..most]).map_err(code)?;
            if got == 0 {
                break;
            }
            let mut rest = &chunk[..got];
            while !rest.is_empty() {
                let mut wrote = 0;
                // SAFETY: `rest` is valid for its length.
                unsafe {
                    to.Write(rest.as_ptr().cast(), rest.len() as u32, Some(&mut wrote))
                        .ok()?;
                }
                if wrote == 0 {
                    return Err(STG_E_ACCESSDENIED.into());
                }
                rest = rest.get(wrote as usize..).unwrap_or_default();
            }
            done += got as u64;
        }
        for out in [read, written] {
            // SAFETY: valid or null.
            if let Some(out) = unsafe { out.as_mut() } {
                *out = done;
            }
        }
        Ok(())
    }

    fn Commit(&self, _: &STGC) -> windows::core::Result<()> {
        Ok(())
    }

    fn Revert(&self) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, stat: *mut STATSTG, _: &STATFLAG) -> windows::core::Result<()> {
        if stat.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null, and the caller has room for it.
        unsafe {
            stat.write(STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: self.size,
                ..Default::default()
            });
        }
        Ok(())
    }

    fn Clone(&self) -> windows::core::Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}
