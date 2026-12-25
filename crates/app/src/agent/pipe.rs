//! The two pipes to the agent. Windows itself decides who may open which:
//!
//! - the user's pipe is for programs of whoever is signed in at this machine's screen,
//! - the administrator's pipe is for programs with administrator rights in effect.
//!
//! In turn, the client only believes a pipe that the system owns. Any program could have made
//! one of the same name.

use super::message::{Answer, MAX_LEN, Malformed, Request};
use crate::rights::{self, Descriptor};
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, IntoRawHandle, RawHandle};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::time::{sleep, timeout};
use windows::Win32::Foundation::{ERROR_PIPE_BUSY, HANDLE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, SECURITY_ANONYMOUS};
use windows::Win32::System::Pipes::GetNamedPipeClientSessionId;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;

const TIME_LIMIT: Duration = Duration::from_secs(3);
const BUSY_WAIT: Duration = Duration::from_millis(50);
/// All of a kind together. Whoever fills them up shuts out only their own window.
const MAX_CLIENTS: usize = 8;

/// Read, write, look at the attributes and at the owner. It leaves out the right to make another
/// end of the pipe, which "write" in general includes.
const CLIENT_RIGHTS: u32 = 0x0012_0083;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    User,
    Administrator,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::User => r"\\.\pipe\Tether.Agent",
            Self::Administrator => r"\\.\pipe\Tether.Agent.Administrator",
        }
    }

    /// `NU` is everyone who comes over the network, `IU` who signed in at a screen, `BA` the
    /// administrators and `SY` the system. The label at the end keeps out programs with less
    /// trust than usual (`ME`), such as a browser's, or than an administrator's (`HI`).
    fn access(self) -> String {
        let (who, label) = match self {
            Self::User => ("IU", "ME"),
            Self::Administrator => ("BA", "HI"),
        };
        format!(
            "O:SYD:P(D;;GA;;;NU)(A;;FA;;;SY)(A;;0x{CLIENT_RIGHTS:x};;;{who})S:(ML;;NWNR;;;{label})"
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PipeError {
    #[error("Tether's service does not answer")]
    Silent,
    #[error("another program pretends to be Tether's service")]
    Impostor,
    #[error(transparent)]
    Malformed(#[from] Malformed),
    #[error("{0}")]
    Refused(String),
    #[error("Tether's service cannot be reached: {0}")]
    Io(#[from] io::Error),
}

fn own_session() -> io::Result<u32> {
    let mut session = 0;
    // SAFETY: a valid local.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }?;
    Ok(session)
}

/// Answers clients until the task is dropped. Returns only if the pipe cannot be made, for
/// example because another program has one of that name.
pub async fn serve(
    kind: Kind,
    answer: impl Fn(Request) -> Answer + Send + Sync + 'static,
) -> io::Result<()> {
    serve_at(kind.name(), &kind.access(), own_session()?, answer).await
}

async fn serve_at(
    name: &str,
    access: &str,
    session: u32,
    answer: impl Fn(Request) -> Answer + Send + Sync + 'static,
) -> io::Result<()> {
    let access = Descriptor::new(access)?;
    let answer = Arc::new(answer);
    let create = |first: bool| {
        let mut attributes = access.attributes();
        // SAFETY: valid attributes, whose descriptor outlives the call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .max_instances(MAX_CLIENTS)
                .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
        }
    };
    let mut waiting = create(true)?;
    loop {
        waiting.connect().await?;
        // The next one must exist before this one ends, so that nobody can take the name.
        let next = loop {
            match create(false) {
                Ok(next) => break next,
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {
                    sleep(BUSY_WAIT).await;
                }
                Err(e) => return Err(e),
            }
        };
        let client = std::mem::replace(&mut waiting, next);
        let answer = answer.clone();
        tokio::spawn(async move {
            let _ = timeout(TIME_LIMIT, converse(client, session, &*answer)).await;
        });
    }
}

async fn converse(
    mut client: NamedPipeServer,
    session: u32,
    answer: &(impl Fn(Request) -> Answer + ?Sized),
) -> Result<(), PipeError> {
    let mut theirs = u32::MAX;
    // SAFETY: a live pipe and a valid local.
    unsafe { GetNamedPipeClientSessionId(HANDLE(client.as_raw_handle()), &mut theirs) }
        .map_err(io::Error::from)?;
    // Another user may be signed in behind the one who sits here.
    if theirs != session {
        return Ok(());
    }
    let request = Request::parse(&receive(&mut client).await?)?;
    send(&mut client, &answer(request).encode()).await?;
    // Closing first could discard what was not read yet.
    let _ = client.read(&mut [0]).await;
    Ok(())
}

async fn send(pipe: &mut (impl AsyncWriteExt + Unpin), bytes: &[u8]) -> io::Result<()> {
    let mut message = (bytes.len() as u32).to_be_bytes().to_vec();
    message.extend(bytes);
    pipe.write_all(&message).await
}

async fn receive(pipe: &mut (impl AsyncReadExt + Unpin)) -> Result<Vec<u8>, PipeError> {
    let len = pipe.read_u32().await? as usize;
    if len > MAX_LEN {
        return Err(Malformed.into());
    }
    let mut bytes = vec![0; len];
    pipe.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// Asks the agent. A refusal is an error.
pub async fn ask(kind: Kind, request: &Request) -> Result<Answer, PipeError> {
    ask_at(kind.name(), request, |pipe| {
        rights::is_owned_by_system(HANDLE(pipe))
    })
    .await
}

async fn ask_at(
    name: &str,
    request: &Request,
    trusted: impl Fn(RawHandle) -> bool,
) -> Result<Answer, PipeError> {
    let work = async {
        let mut pipe = open_when_free(name).await?;
        if !trusted(pipe.as_raw_handle()) {
            return Err(PipeError::Impostor);
        }
        send(&mut pipe, &request.encode()).await?;
        match Answer::parse(&receive(&mut pipe).await?)? {
            Answer::Failed(reason) => Err(PipeError::Refused(reason)),
            answer => Ok(answer),
        }
    };
    timeout(TIME_LIMIT, work)
        .await
        .unwrap_or(Err(PipeError::Silent))
}

async fn open_when_free(name: &str) -> io::Result<NamedPipeClient> {
    loop {
        match open(name) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {
                sleep(BUSY_WAIT).await;
            }
            other => return other,
        }
    }
}

fn open(name: &str) -> io::Result<NamedPipeClient> {
    let file = OpenOptions::new()
        .access_mode(CLIENT_RIGHTS)
        .custom_flags(FILE_FLAG_OVERLAPPED.0)
        // Whoever owns the pipe must not act in our name.
        .security_qos_flags(SECURITY_ANONYMOUS.0)
        .open(name)?;
    // SAFETY: a pipe opened for overlapped use, which now belongs to the result.
    unsafe { NamedPipeClient::from_raw_handle(file.into_raw_handle()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// A pipe that this test's own user may open, and the task that serves it.
    fn server(rights: &str, session: u32) -> (String, tokio::task::JoinHandle<io::Result<()>>) {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Relaxed);
        let name = format!(r"\\.\pipe\Tether.Test.{}.{number}", std::process::id());
        let access = format!("D:P(A;;{rights};;;{})", rights::own_user().unwrap());
        let task = tokio::spawn({
            let name = name.clone();
            async move {
                serve_at(&name, &access, session, |request| match request {
                    Request::Status => Answer::Done,
                    _ => Answer::Failed("no".into()),
                })
                .await
            }
        });
        (name, task)
    }

    async fn ready(name: &str) {
        for _ in 0..200 {
            if open(name).is_ok() {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
        panic!("no pipe: {:?}", open(name).err());
    }

    #[tokio::test]
    async fn requests_are_answered_and_refusals_are_errors() {
        let (name, _task) = server("FA", own_session().unwrap());
        ready(&name).await;
        for _ in 0..20 {
            let answer = ask_at(&name, &Request::Status, |_| true).await;
            assert_eq!(answer.unwrap(), Answer::Done);
        }
        let refused = ask_at(&name, &Request::ShowPin, |_| true).await;
        assert!(matches!(refused, Err(PipeError::Refused(_))));
    }

    #[tokio::test]
    async fn a_pipe_of_a_normal_program_is_not_believed() {
        let (name, _task) = server("FA", own_session().unwrap());
        ready(&name).await;
        let trusted = |pipe| rights::is_owned_by_system(HANDLE(pipe));
        let answer = ask_at(&name, &Request::Status, trusted).await;
        assert!(matches!(answer, Err(PipeError::Impostor)), "{answer:?}");
    }

    #[tokio::test]
    async fn someone_in_another_session_gets_no_answer() {
        let (name, _task) = server("FA", own_session().unwrap() + 1);
        ready(&name).await;
        assert!(ask_at(&name, &Request::Status, |_| true).await.is_err());
    }

    #[tokio::test]
    async fn hostile_clients_do_not_stop_the_others() {
        let (name, _task) = server("FA", own_session().unwrap());
        ready(&name).await;
        // Says nothing, and stays.
        let _silent = open_when_free(&name).await.unwrap();
        // Come and leave at once.
        for _ in 0..20 {
            drop(open_when_free(&name).await.unwrap());
        }
        for bytes in [
            &b"\xff\xff\xff\xff"[..],
            b"\0\0\0\0",
            b"\0\0\0\x02\x01\x63",
            b"\0\0\x01\0short",
        ] {
            let mut pipe = open_when_free(&name).await.unwrap();
            pipe.write_all(bytes).await.unwrap();
            drop(pipe);
            let answer = ask_at(&name, &Request::Status, |_| true).await;
            assert_eq!(answer.unwrap(), Answer::Done);
        }
        // More than there are places. They are thrown out after the time limit.
        let crowd: Vec<_> = (0..MAX_CLIENTS * 2).map(|_| open(&name)).collect();
        assert!(crowd.iter().any(Result::is_err));
        sleep(TIME_LIMIT).await;
        let answer = ask_at(&name, &Request::Status, |_| true).await;
        assert_eq!(answer.unwrap(), Answer::Done);
    }

    #[tokio::test]
    async fn a_taken_name_is_an_error() {
        let (name, _task) = server("FA", 0);
        ready(&name).await;
        let second = serve_at(&name, "D:P(A;;FA;;;WD)", 0, |_| Answer::Done);
        let second = timeout(Duration::from_secs(1), second).await;
        assert!(second.expect("must fail at once").is_err());
    }

    /// With the rights that clients get, nobody can add an end of their own to the pipe.
    #[tokio::test]
    async fn clients_cannot_become_servers() {
        let (name, task) = server(&format!("0x{CLIENT_RIGHTS:x}"), own_session().unwrap());
        // The server, which has only these rights here as well, fails at its second end.
        ready(&name).await;
        let ended = timeout(TIME_LIMIT, task).await.expect("must fail soon");
        let error = ended.unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn windows_understands_the_access_lists() {
        for kind in [Kind::User, Kind::Administrator] {
            assert!(Descriptor::new(&kind.access()).is_ok(), "{kind:?}");
        }
        assert!(!Kind::Administrator.access().contains("IU"));
    }
}
