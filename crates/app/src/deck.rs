//! Lets a paired phone use its panel. The work is done by `tether panel`, a process with the
//! rights of the user who is signed in. We only pass bytes on: this process may have all rights,
//! and nothing that a phone sends should ever be understood by one that has.

use crate::rights;
use crate::service::launch;
use net::{Connection, DeviceId, Panel};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{interval, sleep};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// Phones that can have their panel open at the same time.
const MAX_PANELS: usize = 4;
/// How soon a panel ends after the user has forbidden it.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);
const BUFFER: usize = 16 << 10;
/// A phone that comes back sooner waits. Starting processes is work.
const MIN_LIFE: Duration = Duration::from_secs(1);
/// In milliseconds, for a process to end by itself.
const END_LIMIT: u32 = 500;

/// What a phone may do. No value stands for nothing at all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rights {
    pub view_only: bool,
}

/// Whose rights and settings the panel gets.
#[derive(Clone)]
pub enum User {
    /// Those of this process, with this folder.
    Own(PathBuf),
    /// Those of whoever is signed in. Only the system can do that.
    SignedIn,
}

/// The panels that are open.
#[derive(Default)]
pub struct Deck(Vec<(DeviceId, Connection, JoinHandle<()>)>);

impl Deck {
    /// `rights` is asked again and again, so that a change counts at once.
    pub fn open(
        &mut self,
        panel: Panel,
        user: User,
        rights: impl Fn(DeviceId) -> Option<Rights> + Send + Sync + 'static,
    ) {
        let id = panel.device.id;
        self.0.retain(|(_, _, serving)| !serving.is_finished());
        // The same phone, back after its connection broke.
        let old = self.0.iter().position(|(known, _, _)| *known == id);
        let old = old.map(|index| {
            let (_, connection, serving) = self.0.remove(index);
            connection.close(0u32.into(), b"");
            serving
        });
        let Some(rights_now) = rights(id).filter(|_| self.0.len() < MAX_PANELS) else {
            return panel.refuse();
        };
        let connection = panel.connection.clone();
        let serving = tokio::spawn(async move {
            // So there is never more than one process for a phone.
            if let Some(old) = old {
                let _ = old.await;
            }
            let connection = panel.connection.clone();
            if connection.close_reason().is_some() {
                return;
            }
            let began = Instant::now();
            let start = move || Process::start(&user, rights_now).ok();
            let Ok(Some(process)) = tokio::task::spawn_blocking(start).await else {
                return panel.refuse();
            };
            let Process { input, output, end } = process;
            let mut check = interval(CHECK_INTERVAL);
            let still_allowed = async {
                loop {
                    check.tick().await;
                    if rights(id) != Some(rights_now) {
                        return;
                    }
                }
            };
            // What was asked for before the user forbade it must not happen any more.
            let limit = tokio::select! {
                () = serve(panel, input, output) => END_LIMIT,
                () = still_allowed => 0,
            };
            connection.close(0u32.into(), b"");
            let _ = tokio::task::spawn_blocking(move || end.finish(limit)).await;
            sleep(MIN_LIFE.saturating_sub(began.elapsed())).await;
        });
        self.0.push((id, connection, serving));
    }
}

async fn serve(panel: Panel, mut input: Input, mut output: Output) {
    let (mut to_phone, mut from_phone) = panel.stream;
    let (requests, mut waiting) = mpsc::channel::<Vec<u8>>(4);
    // Both ends of a pipe block. When this function ends, so do the channels and the threads.
    std::thread::spawn(move || {
        while let Some(bytes) = waiting.blocking_recv() {
            if input
                .write_all(&bytes)
                .and_then(|()| input.flush())
                .is_err()
            {
                return;
            }
        }
    });
    let (sender, mut updates) = mpsc::channel::<Vec<u8>>(4);
    std::thread::spawn(move || {
        let mut buffer = vec![0; BUFFER];
        while let Ok(count @ 1..) = output.read(&mut buffer) {
            if sender.blocking_send(buffer[..count].to_vec()).is_err() {
                return;
            }
        }
    });
    let hear = async {
        let mut buffer = vec![0; BUFFER];
        while let Ok(Some(count)) = from_phone.read(&mut buffer).await {
            if requests.send(buffer[..count].to_vec()).await.is_err() {
                return;
            }
        }
    };
    let tell = async {
        while let Some(bytes) = updates.recv().await {
            if to_phone.write_all(&bytes).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = hear => {}
        () = tell => {}
    }
}

type Input = Box<dyn Write + Send>;
type Output = Box<dyn Read + Send>;

struct Process {
    input: Input,
    output: Output,
    end: End,
}

/// Ends the process if it does not end by itself soon after its input.
enum End {
    Own(std::process::Child),
    Other(launch::Child),
}

impl Process {
    fn start(user: &User, allowed: Rights) -> crate::Result<Self> {
        let program = std::env::current_exe()?;
        let option = allowed.view_only.then_some("--view-only");
        match user {
            User::Own(_) if rights::is_raised() => Err("started as administrator".into()),
            User::Own(folder) => {
                let mut child = Command::new(program)
                    .arg("panel")
                    .args(option)
                    .env("TETHER_FOLDER", folder)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW.0)
                    .spawn()?;
                let input = child.stdin.take().ok_or("no input")?;
                let output = child.stdout.take().ok_or("no output")?;
                Ok(Self {
                    input: Box::new(input),
                    output: Box::new(output),
                    end: End::Own(child),
                })
            }
            User::SignedIn => {
                let arguments = format!("panel {}", option.unwrap_or_default());
                let (mut child, output) = launch::start_as_user(&program, &arguments)?;
                let input = child.take_input().ok_or("no input")?;
                Ok(Self {
                    input: Box::new(input),
                    output: Box::new(output),
                    end: End::Other(child),
                })
            }
        }
    }
}

impl End {
    fn finish(mut self, limit: u32) {
        self.stop(limit);
    }

    /// It has lost its input by now, or will in a moment.
    fn stop(&mut self, limit: u32) {
        match self {
            Self::Own(child) => {
                let began = Instant::now();
                let limit = Duration::from_millis(limit.into());
                while began.elapsed() < limit && matches!(child.try_wait(), Ok(None)) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = child.kill();
                let _ = child.wait();
            }
            Self::Other(child) => child.stop(limit),
        }
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.stop(0);
    }
}
