//! Starts a program in another session, with this process's own rights.

use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use windows::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityIdentification, SetTokenInformation, TOKEN_ALL_ACCESS,
    TOKEN_DUPLICATE, TokenPrimary, TokenSessionId,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken};
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PWSTR, Result, w};

/// In milliseconds. Windows needs a moment to end even a program that it ends by force.
const FORCED_LIMIT: u32 = 5000;

pub struct Child {
    process: OwnedHandle,
    /// Closing it asks the program to end.
    input: Option<OwnedHandle>,
}

impl Child {
    pub fn handle(&self) -> HANDLE {
        HANDLE(self.process.as_raw_handle())
    }

    /// Whoever takes it has to close it, to ask the program to end.
    pub fn take_input(&mut self) -> Option<File> {
        self.input.take().map(File::from)
    }

    /// Returns whether it has ended by then.
    fn wait(&self, millis: u32) -> bool {
        // SAFETY: our own handle.
        unsafe { WaitForSingleObject(self.handle(), millis) == WAIT_OBJECT_0 }
    }

    /// Asks it to end, and ends it by force after `millis`.
    pub fn stop(&mut self, millis: u32) {
        self.input = None;
        if !self.wait(millis) {
            // SAFETY: our own handle.
            let _ = unsafe { TerminateProcess(self.handle(), 1) };
            self.wait(FORCED_LIMIT);
        }
    }
}

/// A command line that starts with the quoted program. Without the quotes, Windows would try
/// `C:\Program.exe` first. The arguments are our own and need no quotes.
pub fn command_line(program: &Path, arguments: &str) -> String {
    format!("\"{}\" {arguments}", program.display())
}

/// SAFETY: `handle` must be open and belong to nobody else.
unsafe fn own(handle: HANDLE) -> OwnedHandle {
    // SAFETY: as the caller promises.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// Returns the reading and the writing end.
fn pipe() -> Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // SAFETY: valid locals. Both handles are new and ours.
    unsafe {
        CreatePipe(&mut read, &mut write, None, 0)?;
        Ok((own(read), own(write)))
    }
}

/// This process's own token, or one like it for another session. The latter needs the rights of
/// the system.
fn token(session: Option<u32>) -> Result<OwnedHandle> {
    let (mut token, mut copy) = (HANDLE::default(), HANDLE::default());
    // SAFETY: valid locals and a value of the stated size. Both handles are new and ours.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &mut token)?;
        let token = own(token);
        DuplicateTokenEx(
            HANDLE(token.as_raw_handle()),
            TOKEN_ALL_ACCESS,
            None,
            SecurityIdentification,
            TokenPrimary,
            &mut copy,
        )?;
        let copy = own(copy);
        if let Some(session) = session {
            SetTokenInformation(
                HANDLE(copy.as_raw_handle()),
                TokenSessionId,
                (&raw const session).cast(),
                size_of::<u32>() as u32,
            )?;
        }
        Ok(copy)
    }
}

/// Starts `program`, and returns it together with what it writes. Without a session, it runs in
/// this one.
pub fn start(program: &Path, arguments: &str, session: Option<u32>) -> Result<(Child, File)> {
    start_with(&token(session)?, None, program, arguments)
}

/// Starts `program` with the ordinary rights and the environment of the user who is signed in to
/// this session. Fails if nobody is. Needs the rights of the system.
pub fn start_as_user(program: &Path, arguments: &str) -> Result<(Child, File)> {
    let mut session = 0;
    let mut token = HANDLE::default();
    // SAFETY: valid locals. The token is new and ours.
    let token = unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session)?;
        WTSQueryUserToken(session, &mut token)?;
        own(token)
    };
    let environment = Environment::of(&token)?;
    start_with(&token, Some(&environment), program, arguments)
}

/// The variables of a user, such as the place of their folders.
struct Environment(*mut core::ffi::c_void);

impl Environment {
    fn of(token: &OwnedHandle) -> Result<Self> {
        let mut block = std::ptr::null_mut();
        // SAFETY: a valid token and local. `drop` frees the block.
        unsafe {
            CreateEnvironmentBlock(&mut block, Some(HANDLE(token.as_raw_handle())), false)?;
        }
        Ok(Self(block))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: it came from `CreateEnvironmentBlock`, and nobody uses it any more.
        let _ = unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

fn start_with(
    token: &OwnedHandle,
    environment: Option<&Environment>,
    program: &Path,
    arguments: &str,
) -> Result<(Child, File)> {
    let (their_input, our_input) = pipe()?;
    let (our_output, their_output) = pipe()?;
    let inherited = [&their_input, &their_output].map(|h| HANDLE(h.as_raw_handle()));
    let mut line: Vec<u16> = command_line(program, arguments)
        .encode_utf16()
        .chain([0])
        .collect();
    let mut desktop: Vec<u16> = "winsta0\\default".encode_utf16().chain([0]).collect();
    let folder = program.parent().unwrap_or(program);
    debug_assert!(
        program
            .as_os_str()
            .encode_wide()
            .all(|c| c != u16::from(b'"'))
    );

    let mut size = 0;
    // SAFETY: the first call only tells the size. The list gets that much aligned memory, and
    // lives, together with the array of handles it points to, until after the process was
    // created. All strings end with a zero and outlive the call.
    unsafe {
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut memory = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(memory.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
        let prepared = (|| {
            for handle in inherited {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
            }
            // Exactly these two, and nothing else that happens to be open.
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(inherited.as_ptr().cast()),
                size_of_val(&inherited),
                None,
                None,
            )
        })();
        let info = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: inherited[0],
                hStdOutput: inherited[1],
                hStdError: INVALID_HANDLE_VALUE,
                ..Default::default()
            },
            lpAttributeList: list,
        };
        let mut made = PROCESS_INFORMATION::default();
        let result = prepared.and_then(|()| {
            CreateProcessAsUserW(
                Some(HANDLE(token.as_raw_handle())),
                &HSTRING::from(program),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                environment.map(|e| e.0.cast_const()),
                &HSTRING::from(folder),
                &info.StartupInfo,
                &mut made,
            )
        });
        DeleteProcThreadAttributeList(list);
        result?;
        drop(own(made.hThread));
        Ok((
            Child {
                process: own(made.hProcess),
                input: Some(our_input),
            },
            File::from(our_output),
        ))
    }
}

/// Presses Ctrl+Alt+Del. Windows accepts that only from a service, and only if the setting
/// `SoftwareSASGeneration` allows it.
pub fn press_secure_attention() -> Result<()> {
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::core::{BOOL, Error, s};
    // SAFETY: the function has this signature, and its library stays loaded.
    unsafe {
        let library = LoadLibraryExW(w!("sas.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let send = GetProcAddress(library, s!("SendSAS")).ok_or_else(Error::from_thread)?;
        let send: unsafe extern "system" fn(BOOL) = std::mem::transmute(send);
        send(false.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn shell() -> std::path::PathBuf {
        let system = &windows::Win32::UI::Shell::FOLDERID_System;
        crate::rights::known_folder(system).unwrap().join("cmd.exe")
    }

    #[test]
    fn the_program_is_quoted() {
        let program = Path::new(r"C:\Program Files\Tether\tether.exe");
        assert_eq!(
            command_line(program, "service run"),
            r#""C:\Program Files\Tether\tether.exe" service run"#
        );
    }

    /// In this session and with this user's own rights, which needs no others.
    #[test]
    fn a_program_ends_when_its_input_does() {
        // `sort` waits until its input ends.
        let (mut child, mut output) = start(&shell(), "/d /c echo hello& sort", None).unwrap();
        let mut hello = [0; 5];
        output.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, b"hello");
        assert!(!child.wait(200));
        child.input = None;
        assert!(child.wait(5000));
    }

    #[test]
    fn a_program_that_does_not_listen_is_ended() {
        // `ping` never reads its input.
        let (mut child, _output) = start(&shell(), "/d /c ping -n 30 127.0.0.1", None).unwrap();
        let start = std::time::Instant::now();
        child.stop(100);
        assert!(child.wait(0));
        assert!(start.elapsed().as_secs() < 10);
    }

    #[test]
    fn a_missing_program_is_an_error() {
        assert!(start(Path::new(r"C:\no such\program.exe"), "", None).is_err());
    }
}
