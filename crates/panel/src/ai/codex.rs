//! Codex's limits. The installed program answers this itself (`codex app-server`: JSON lines over
//! its input and output) and uses its own sign-in, which we never see.

use super::{Limit, Limits, percent, place};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::core::PCWSTR;

const PATIENCE: Duration = Duration::from_secs(15);
/// Seconds between two questions.
const PAUSE: u64 = 5 * 60;
/// The phone may connect often, each time with a new process of ours. So the answer is kept in a
/// file: percentages and times, nothing else.
const FILE: &str = "codex-limits.json";
const MAX_LINE: u64 = 1 << 20;

#[derive(Clone, Deserialize, Serialize)]
struct Asked {
    time: u64,
    /// Nothing if there is no Codex on this PC.
    answer: Option<Limits>,
}

struct Known {
    asking: bool,
    asked: Option<Asked>,
}

static KNOWN: Mutex<Known> = Mutex::new(Known {
    asking: false,
    asked: None,
});

/// The last answer, at once. If it is old, a thread asks for a new one.
pub(super) fn limits(folder: &Path, now: u64) -> Option<Limits> {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if known.asked.is_none() {
        known.asked = std::fs::read(folder.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    }
    let is_old = known.asked.as_ref().is_none_or(|a| is_old(a.time, now));
    if is_old && !known.asking {
        known.asking = true;
        let folder = folder.to_owned();
        std::thread::spawn(move || {
            let asked = Asked {
                time: now,
                answer: find().map(|program| ask(&program, now)),
            };
            if let Ok(bytes) = serde_json::to_vec(&asked) {
                let _ = std::fs::write(folder.join(FILE), bytes);
            }
            let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
            *known = Known {
                asking: false,
                asked: Some(asked),
            };
        });
    }
    let mut answer = known.asked.as_ref()?.answer.clone()?;
    answer
        .limits
        .retain(|limit| limit.resets.is_none_or(|resets| resets > now));
    Some(answer)
}

/// Also if the clock was set back.
fn is_old(time: u64, now: u64) -> bool {
    time > now || now - time >= PAUSE
}

fn ask(program: &Program, now: u64) -> Limits {
    let answer = run(program).ok().map(|answer| parse(&answer));
    match answer {
        Some(limits) if !limits.is_empty() => Limits {
            limits,
            read: Some(now),
            note: None,
        },
        _ => Limits::none("Codex did not tell its limits"),
    }
}

/// How to start Codex without a shell in between.
#[derive(Debug, PartialEq)]
struct Program {
    path: PathBuf,
    /// The script, if the program is Node.
    script: Option<PathBuf>,
}

fn find() -> Option<Program> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
    // Where npm and packaged apps put theirs, in case PATH lacks them.
    folders.push(place("APPDATA").join("npm"));
    folders.push(place("LOCALAPPDATA").join(r"Microsoft\WindowsApps"));
    // A relative folder would let the current one decide what we start.
    folders.retain(|folder| folder.is_absolute());
    find_in(&folders)
}

fn find_in(folders: &[PathBuf]) -> Option<Program> {
    // Not `is_file`: the entry of a packaged app cannot be opened like a file.
    let exists = |path: &PathBuf| path.symlink_metadata().is_ok_and(|data| !data.is_dir());
    folders.iter().find_map(|folder| {
        let program = folder.join("codex.exe");
        if exists(&program) {
            return Some(Program {
                path: program,
                script: None,
            });
        }
        if !exists(&folder.join("codex.cmd")) {
            return None;
        }
        // npm's command is a script for a script for this program.
        let packages = folder.join(r"node_modules\@openai");
        let kind = if cfg!(target_arch = "aarch64") {
            r"codex-win32-arm64\vendor\aarch64-pc-windows-msvc"
        } else {
            r"codex-win32-x64\vendor\x86_64-pc-windows-msvc"
        };
        let inner = [
            packages.join(r"codex\node_modules\@openai").join(kind),
            packages.join(kind),
        ];
        let program = inner
            .iter()
            .flat_map(|vendor| ["bin", "codex"].map(|name| vendor.join(name).join("codex.exe")))
            .find(exists);
        if let Some(path) = program {
            return Some(Program { path, script: None });
        }
        let script = Some(packages.join(r"codex\bin\codex.js")).filter(exists)?;
        let near = std::iter::once(folder).chain(folders);
        let node = near.map(|folder| folder.join("node.exe")).find(exists)?;
        Some(Program {
            path: node,
            script: Some(script),
        })
    })
}

/// Everything that is started inside ends when this is dropped, and also if we crash.
struct Job(OwnedHandle);

impl Job {
    fn new() -> io::Result<Self> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the new handle has no other owner, and the pointer and length are those of a
        // live local of the type that this class asks for.
        unsafe {
            let job = Self(OwnedHandle::from_raw_handle(
                CreateJobObjectW(None, PCWSTR::null())?.0,
            ));
            SetInformationJobObject(
                HANDLE(job.0.as_raw_handle()),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )?;
            Ok(job)
        }
    }

    fn add(&self, process: &impl AsRawHandle) -> io::Result<()> {
        // SAFETY: both handles are open for as long as these references live.
        unsafe {
            AssignProcessToJobObject(
                HANDLE(self.0.as_raw_handle()),
                HANDLE(process.as_raw_handle()),
            )?;
        }
        Ok(())
    }
}

/// Asks and ends the program again, with everything that it started.
fn run(program: &Program) -> io::Result<Value> {
    let job = Job::new()?;
    let mut child = Command::new(&program.path)
        .args(&program.script)
        .arg("app-server")
        // So that no project's settings count.
        .current_dir(place("USERPROFILE"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let result = job.add(&child).and_then(|()| {
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let (lines, waiting) = channel();
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            loop {
                let mut line = Vec::new();
                let read = (&mut output).take(MAX_LINE).read_until(b'\n', &mut line);
                if !matches!(read, Ok(1..)) || lines.send(line).is_err() {
                    return;
                }
            }
        });
        talk(input, &waiting, Instant::now() + PATIENCE)
    });
    let _ = child.kill();
    drop(job);
    let _ = child.wait();
    result
}

fn talk(mut input: impl Write, lines: &Receiver<Vec<u8>>, deadline: Instant) -> io::Result<Value> {
    let mut say = |message: Value| {
        input.write_all(format!("{message}\n").as_bytes())?;
        input.flush()
    };
    say(json!({"id": 1, "method": "initialize", "params": {
        "clientInfo": {"name": "panel", "title": null, "version": env!("CARGO_PKG_VERSION")}}}))?;
    answer_to(1, lines, deadline)?;
    say(json!({"method": "initialized"}))?;
    say(json!({"id": 2, "method": "account/rateLimits/read"}))?;
    answer_to(2, lines, deadline)
}

/// Skips the news that the program sends in between.
fn answer_to(id: u64, lines: &Receiver<Vec<u8>>, deadline: Instant) -> io::Result<Value> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = lines
            .recv_timeout(left)
            .map_err(|_| io::ErrorKind::TimedOut)?;
        let Ok(mut message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if message["id"] == id && message.get("method").is_none() {
            return match message.get_mut("result") {
                Some(result) => Ok(result.take()),
                None => Err(io::ErrorKind::Other.into()),
            };
        }
    }
}

fn parse(answer: &Value) -> Vec<Limit> {
    let limits = &answer["rateLimits"];
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|key| {
            let window = limits.get(key)?;
            Some(Limit {
                name: name(window["windowDurationMins"].as_u64()),
                percent: percent(window["usedPercent"].as_f64()?)?,
                resets: window["resetsAt"].as_u64(),
            })
        })
        .collect()
}

fn name(minutes: Option<u64>) -> String {
    const DAY: u64 = 24 * 60;
    match minutes {
        None | Some(0) => "Limit".into(),
        Some(minutes) if minutes == 7 * DAY => "Week".into(),
        Some(DAY) => "Day".into(),
        Some(60) => "1 hour".into(),
        Some(minutes) if minutes % DAY == 0 => format!("{} days", minutes / DAY),
        Some(minutes) if minutes % 60 == 0 => format!("{} hours", minutes / 60),
        Some(minutes) => format!("{minutes} minutes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_understood() {
        let answer = json!({"rateLimits": {
            "primary": {"usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1_800_000_000},
            "secondary": {"usedPercent": 9, "windowDurationMins": 10_080, "resetsAt": null},
            "planType": "plus"}});
        let limit = |name: &str, percent, resets| Limit {
            name: name.into(),
            percent,
            resets,
        };
        assert_eq!(
            parse(&answer),
            [
                limit("5 hours", 12, Some(1_800_000_000)),
                limit("Week", 9, None)
            ]
        );
        for other in [
            json!(null),
            json!({"rateLimits": null}),
            json!({"rateLimits": {"primary": null, "secondary": {"usedPercent": "x"}}}),
        ] {
            assert!(parse(&other).is_empty());
        }
        assert_eq!(name(Some(43_200)), "30 days");
        assert_eq!(name(Some(45)), "45 minutes");
    }

    fn conversation(lines: &[&str]) -> (io::Result<Value>, String) {
        let (sender, receiver) = channel();
        for line in lines {
            sender.send(line.as_bytes().to_vec()).unwrap();
        }
        let mut said = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(50);
        let result = talk(&mut said, &receiver, deadline);
        (result, String::from_utf8(said).unwrap())
    }

    #[test]
    fn it_asks_in_the_right_order_and_skips_news() {
        let (result, said) = conversation(&[
            "not JSON",
            r#"{"method":"news","params":{}}"#,
            r#"{"id":1,"result":{}}"#,
            r#"{"id":2,"method":"a question for us"}"#,
            r#"{"id":2,"result":{"rateLimits":{}}}"#,
        ]);
        assert_eq!(result.unwrap(), json!({"rateLimits": {}}));
        let methods: Vec<Value> = said
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["method"].take())
            .collect();
        assert_eq!(
            methods,
            ["initialize", "initialized", "account/rateLimits/read"]
        );
        assert!(conversation(&[r#"{"id":1,"error":{}}"#]).0.is_err());
        let silent = conversation(&[]).0.unwrap_err();
        assert_eq!(silent.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn it_is_not_asked_all_the_time() {
        assert!(!is_old(1000, 1000 + PAUSE - 1));
        assert!(is_old(1000, 1000 + PAUSE));
        assert!(is_old(1000, 999));
    }

    #[test]
    fn the_program_behind_the_command_of_npm_is_found() {
        let folder = std::env::temp_dir().join(format!("tether-npm-{}", std::process::id()));
        let make = |path: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        };
        let folders = [folder.clone()];
        assert_eq!(find_in(&folders), None);
        make("codex.cmd");
        assert_eq!(find_in(&folders), None);
        let script = make(r"node_modules\@openai\codex\bin\codex.js");
        let node = make("node.exe");
        let expected = Program {
            path: node,
            script: Some(script),
        };
        assert_eq!(find_in(&folders), Some(expected));
        let path = make("codex.exe");
        let expected = Program { path, script: None };
        assert_eq!(find_in(&folders), Some(expected));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_job_ends_what_is_in_it() {
        let job = Job::new().unwrap();
        let mut child = Command::new("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .unwrap();
        job.add(&child).unwrap();
        let start = Instant::now();
        drop(job);
        child.wait().unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
