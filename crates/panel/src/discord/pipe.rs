//! The local pipe of the Discord app: frames of a kind, a length and JSON. All input and output is
//! overlapped, so that waiting for Discord ends at once when the panel closes.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{
    ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, SetEvent, WaitForMultipleObjects,
};
use windows::core::{HSTRING, PCWSTR};

/// Longer than a list of all servers has reason to be.
pub(super) const MAX_FRAME: usize = 4 << 20;
const PIECE: usize = 16 << 10;
/// For writing. Discord reads at once, unless it hangs.
const PATIENCE: Duration = Duration::from_secs(5);

/// What a frame is.
pub(super) mod kind {
    pub const HANDSHAKE: u32 = 0;
    pub const FRAME: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const PING: u32 = 3;
    pub const PONG: u32 = 4;
}

pub(super) type Frame = (u32, Vec<u8>);

pub(super) fn to_bytes(kind: u32, body: &[u8]) -> Vec<u8> {
    let length = body.len() as u32;
    [&kind.to_le_bytes(), &length.to_le_bytes(), body].concat()
}

/// Takes the first frame off, once it is there as a whole.
pub(super) fn take_frame(bytes: &mut Vec<u8>) -> io::Result<Option<Frame>> {
    let Some((head, rest)) = bytes.split_first_chunk::<8>() else {
        return Ok(None);
    };
    let [a, b, c, d, e, f, g, h] = *head;
    let (kind, length) = (
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]) as usize,
    );
    if length > MAX_FRAME {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let Some(body) = rest.get(..length) else {
        return Ok(None);
    };
    let body = body.to_vec();
    bytes.drain(..8 + length);
    Ok(Some((kind, body)))
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn event(manual: bool) -> io::Result<OwnedHandle> {
    // SAFETY: the new handle has no other owner.
    unsafe {
        let event = CreateEventW(None, manual, false, PCWSTR::null())?;
        Ok(OwnedHandle::from_raw_handle(event.0))
    }
}

/// How another thread interrupts one that waits for Discord.
pub(super) struct Wake {
    event: OwnedHandle,
    stop: AtomicBool,
}

impl Wake {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            event: event(false)?,
            stop: AtomicBool::new(false),
        })
    }

    pub fn wake(&self) {
        // SAFETY: the event is open for as long as `self` lives.
        let _ = unsafe { SetEvent(raw(&self.event)) };
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Returns early if woken.
    pub fn sleep(&self, time: Duration) {
        wait(&[raw(&self.event)], time);
    }
}

/// The number of the first that is set.
fn wait(events: &[HANDLE], time: Duration) -> Option<usize> {
    // One more, so that a rest of a millisecond does not become a busy loop.
    let time = u32::try_from(time.as_millis() + 1).unwrap_or(u32::MAX - 1);
    // SAFETY: the callers own these events.
    let result = unsafe { WaitForMultipleObjects(events, false, time) };
    let number = result.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    (number < events.len()).then_some(number)
}

/// What Windows works on while a call is pending. It must neither move nor be freed before that
/// has ended, so it is reached only through a raw pointer.
struct Work {
    overlapped: OVERLAPPED,
    buffer: [u8; PIECE],
}

/// One direction of the pipe. It must be dropped before the pipe is closed.
struct Lane {
    pipe: HANDLE,
    work: *mut Work,
    done: OwnedHandle,
    pending: bool,
}

impl Lane {
    fn new(pipe: &OwnedHandle) -> io::Result<Self> {
        let done = event(true)?;
        let work = Box::new(Work {
            overlapped: OVERLAPPED {
                hEvent: raw(&done),
                ..OVERLAPPED::default()
            },
            buffer: [0; PIECE],
        });
        Ok(Self {
            pipe: raw(pipe),
            work: Box::into_raw(work),
            done,
            pending: false,
        })
    }

    fn note(&mut self, result: windows::core::Result<()>) -> io::Result<()> {
        match result {
            Err(e) if e.code() != ERROR_IO_PENDING.to_hresult() => Err(e.into()),
            // The event is set also if the call was done at once.
            _ => {
                self.pending = true;
                Ok(())
            }
        }
    }

    fn start_read(&mut self) -> io::Result<()> {
        if self.pending {
            return Ok(());
        }
        // SAFETY: nothing is pending, so Windows does not use `work` now. It stays where it is
        // until the call has ended, which `finish` and `drop` wait for.
        let result = unsafe {
            let buffer = &mut (*self.work).buffer;
            ReadFile(
                self.pipe,
                Some(buffer),
                None,
                Some(&raw mut (*self.work).overlapped),
            )
        };
        self.note(result)
    }

    /// No more than a piece.
    fn start_write(&mut self, bytes: &[u8]) -> io::Result<()> {
        // SAFETY: as in `start_read`; `write` finishes each piece before the next.
        let result = unsafe {
            let buffer = &mut (&mut (*self.work).buffer)[..bytes.len()];
            buffer.copy_from_slice(bytes);
            WriteFile(
                self.pipe,
                Some(buffer),
                None,
                Some(&raw mut (*self.work).overlapped),
            )
        };
        self.note(result)
    }

    /// Waits for the end of the pending call and returns how many bytes it moved.
    fn finish(&mut self) -> io::Result<usize> {
        let mut moved = 0;
        // SAFETY: a call with this structure is pending or has just ended, and it is still there.
        let result = unsafe {
            GetOverlappedResult(
                self.pipe,
                &raw const (*self.work).overlapped,
                &mut moved,
                true,
            )
        };
        self.pending = false;
        result?;
        Ok(moved as usize)
    }

    fn cancel(&mut self) {
        if self.pending {
            // SAFETY: as in `finish`, which waits until Windows has let go of it.
            let _ = unsafe { CancelIoEx(self.pipe, Some(&raw const (*self.work).overlapped)) };
            let _ = self.finish();
        }
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.cancel();
        // SAFETY: it came from `Box::into_raw`, and nothing is pending any more.
        drop(unsafe { Box::from_raw(self.work) });
    }
}

/// What ended a wait.
#[derive(Debug, PartialEq)]
pub(super) enum News {
    Frame(u32, Vec<u8>),
    /// Somebody wants something, or wants us to stop.
    Woken,
    Nothing,
}

pub(super) struct Pipe<'a> {
    // In this order: the lanes end their calls before the pipe closes.
    reading: Lane,
    writing: Lane,
    _pipe: OwnedHandle,
    incoming: Vec<u8>,
    wake: &'a Wake,
}

impl<'a> Pipe<'a> {
    /// Connects to the first Discord that belongs to the same user. Discord counts its pipes up if
    /// several of its versions run.
    pub fn open(prefix: &str, wake: &'a Wake) -> Option<Self> {
        (0..10).find_map(|number| Self::connect(&format!("{prefix}{number}"), wake).ok())
    }

    fn connect(name: &str, wake: &'a Wake) -> io::Result<Self> {
        // SAFETY: the name is a live string, and the new handle has no other owner. The other side
        // may learn who we are, but may not act as us.
        let pipe = unsafe {
            OwnedHandle::from_raw_handle(
                CreateFileW(
                    &HSTRING::from(name),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )?
                .0,
            )
        };
        // Any program of any user may offer a pipe of this name. This one is about to get a
        // sign-in, so it must belong to somebody who could read that anyway.
        if !is_of_same_user(&pipe)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            reading: Lane::new(&pipe)?,
            writing: Lane::new(&pipe)?,
            _pipe: pipe,
            incoming: Vec::new(),
            wake,
        })
    }

    pub fn write(&mut self, kind: u32, body: &[u8]) -> io::Result<()> {
        for piece in to_bytes(kind, body).chunks(PIECE) {
            self.writing.start_write(piece)?;
            if wait(&[raw(&self.writing.done)], PATIENCE).is_none() {
                self.writing.cancel();
                return Err(io::ErrorKind::TimedOut.into());
            }
            if self.writing.finish()? != piece.len() {
                return Err(io::ErrorKind::WriteZero.into());
            }
        }
        Ok(())
    }

    /// An error means that the pipe is of no more use.
    pub fn next(&mut self, time: Duration) -> io::Result<News> {
        loop {
            if let Some((kind, body)) = take_frame(&mut self.incoming)? {
                return Ok(News::Frame(kind, body));
            }
            self.reading.start_read()?;
            // The wake comes first, so that a busy pipe cannot keep us from stopping.
            match wait(&[raw(&self.wake.event), raw(&self.reading.done)], time) {
                Some(0) => return Ok(News::Woken),
                Some(_) => {}
                None => return Ok(News::Nothing),
            }
            let read = self.reading.finish()?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            // SAFETY: nothing is pending after `finish`, so only we use the buffer now.
            let buffer = unsafe { &(&(*self.reading.work).buffer)[..read] };
            self.incoming.extend_from_slice(buffer);
        }
    }
}

fn is_of_same_user(pipe: &OwnedHandle) -> io::Result<bool> {
    let mut id = 0;
    // SAFETY: the pipe is open, the output is a local, and the new handle has no other owner. The
    // one of the current process needs no closing.
    let (server, own) = unsafe {
        GetNamedPipeServerProcessId(raw(pipe), &mut id)?;
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id)?;
        let process = OwnedHandle::from_raw_handle(process.0);
        (User::of(raw(&process))?, User::of(GetCurrentProcess())?)
    };
    // SAFETY: both point into buffers that live until the end of this function.
    Ok(unsafe { EqualSid(server.sid(), own.sid()) }.is_ok())
}

/// `TOKEN_USER`, followed by the user's id that it points to. Of `u64`, so that it is aligned.
struct User([u64; 16]);

impl User {
    /// # Safety
    /// The process must be open for queries.
    unsafe fn of(process: HANDLE) -> io::Result<Box<Self>> {
        // On the heap, because the structure points into itself.
        let mut user = Box::new(Self([0; 16]));
        let mut token = HANDLE::default();
        // SAFETY: the caller vouches for the process. The token has no other owner, and the buffer
        // has the length that Windows is told.
        unsafe {
            OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
            let token = OwnedHandle::from_raw_handle(token.0);
            GetTokenInformation(
                raw(&token),
                TokenUser,
                Some(user.0.as_mut_ptr().cast()),
                size_of_val(&user.0) as u32,
                &mut 0,
            )?;
        }
        Ok(user)
    }

    fn sid(&self) -> windows::Win32::Security::PSID {
        // SAFETY: `of` has filled it with this structure, and it is aligned for it.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_put_together_from_pieces() {
        let mut bytes = to_bytes(kind::FRAME, b"{}");
        assert_eq!(bytes, [1, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
        bytes.extend(to_bytes(kind::PING, b""));
        let mut incoming = Vec::new();
        let mut frames = Vec::new();
        for byte in bytes {
            incoming.push(byte);
            frames.extend(take_frame(&mut incoming).unwrap());
        }
        assert_eq!(frames, [(1, b"{}".to_vec()), (3, Vec::new())]);
        assert!(incoming.is_empty());
    }

    #[test]
    fn a_frame_that_is_too_long_is_refused_before_it_is_read() {
        let mut bytes = [1_u32.to_le_bytes(), u32::MAX.to_le_bytes()].concat();
        assert!(take_frame(&mut bytes).is_err());
    }
}
