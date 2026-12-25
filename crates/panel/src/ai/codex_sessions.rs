//! Which Codex sessions run, from the logs that Codex writes (undocumented). Only the end of a log
//! is read, and of that only the kind of each entry and the folder.

use super::{Session, State, project_name};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The logs do not tell when a session is closed, so one that has been silent this long is left out.
const RECENT: Duration = Duration::from_secs(30 * 60);
const TAIL: u64 = 256 << 10;
/// Logs lie in a folder for each day on which a session began.
const DAYS: usize = 3;
const FILES: usize = 40;

/// Of one log, as it was when it had this time and length.
struct Known {
    stamp: (SystemTime, u64),
    session: Session,
}

pub(super) struct Sessions {
    folder: PathBuf,
    known: BTreeMap<PathBuf, Known>,
}

impl Sessions {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            known: BTreeMap::new(),
        }
    }

    /// One for each project: Codex writes a log of its own for every helper of a session.
    pub fn read(&mut self, now: SystemTime) -> Vec<Session> {
        let mut known = BTreeMap::new();
        for path in newest_logs(&self.folder) {
            // The time in the listing of a folder is old while the file is open. This one is not.
            let Ok(data) = std::fs::metadata(&path) else {
                continue;
            };
            let Ok(time) = data.modified() else { continue };
            if now.duration_since(time).is_ok_and(|age| age > RECENT) {
                continue;
            }
            let stamp = (time, data.len());
            let before = self.known.remove(&path).filter(|k| k.stamp == stamp);
            let now = before.or_else(|| {
                let session = parse(&tail(&path).ok()?);
                Some(Known { stamp, session })
            });
            if let Some(now) = now {
                known.insert(path, now);
            }
        }
        self.known = known;
        let mut projects: BTreeMap<&str, &Session> = BTreeMap::new();
        for Known { session, .. } in self.known.values() {
            let one = projects.entry(&session.name).or_insert(session);
            if session.state < one.state {
                *one = session;
            }
        }
        projects.into_values().cloned().collect()
    }
}

/// Year, month and day are folders whose names sort by time, and so do the logs.
fn newest_logs(folder: &Path) -> Vec<PathBuf> {
    let mut days = vec![folder.to_owned()];
    for _ in 0..3 {
        days = days.iter().flat_map(|day| last(day, DAYS)).collect();
        days.sort();
        days.reverse();
        days.truncate(DAYS);
    }
    let logs = days.iter().flat_map(|day| last(day, FILES));
    logs.filter(|path| path.extension().is_some_and(|ending| ending == "jsonl"))
        .take(FILES)
        .collect()
}

fn last(folder: &Path, count: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    paths.reverse();
    paths.truncate(count);
    paths
}

fn tail(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn parse(tail: &[u8]) -> Session {
    #[derive(Deserialize)]
    struct Line {
        payload: Payload,
    }
    #[derive(Deserialize)]
    struct Payload {
        #[serde(rename = "type")]
        kind: Option<String>,
        cwd: Option<String>,
    }
    // Without any beginning or end in sight, it is in the middle of a long turn.
    let mut state = State::Working;
    let mut name = None;
    // The first line may be only the end of one. It does not parse, and is skipped like all others
    // that we do not know.
    for line in tail.split(|&byte| byte == b'\n') {
        let Ok(Line { payload }) = serde_json::from_slice(line) else {
            continue;
        };
        match payload.kind.as_deref() {
            Some("task_started") => state = State::Working,
            Some("task_complete" | "turn_aborted") => state = State::Done,
            _ => {}
        }
        name = payload.cwd.and_then(|cwd| project_name(&cwd)).or(name);
    }
    Session {
        name: name.unwrap_or_else(|| "Codex".into()),
        tool: "Codex",
        state: Some(state),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = r#"{"type":"event_msg","payload":{"type":"task_started"}}"#;
    const PLACE: &str = r#"{"type":"turn_context","payload":{"cwd":"D:\\Work\\Example"}}"#;
    const END: &str =
        r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"private"}}"#;

    #[test]
    fn the_last_turn_tells_the_state() {
        let read = |lines: &[&str]| {
            let session = parse(lines.join("\n").as_bytes());
            (session.name, session.state)
        };
        let working = Some(State::Working);
        assert_eq!(read(&[START, PLACE]), ("Example".into(), working));
        assert_eq!(
            read(&["half a line\"}}", START, PLACE, END]),
            ("Example".into(), Some(State::Done))
        );
        assert_eq!(read(&[PLACE, END, START]).1, working);
        assert_eq!(read(&["", "[]", "\u{0}"]), ("Codex".into(), working));
    }

    #[test]
    fn recent_logs_are_found_and_one_project_is_one_session() {
        let folder = std::env::temp_dir().join(format!("tether-codex-{}", std::process::id()));
        let day = folder.join("2026").join("12").join("26");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("a.jsonl"), [START, PLACE].join("\n")).unwrap();
        std::fs::write(day.join("b.jsonl"), [START, PLACE, END].join("\n")).unwrap();
        std::fs::write(day.join("c.txt"), START).unwrap();
        let mut sessions = Sessions::new(folder.clone());
        let now = SystemTime::now();
        let read = sessions.read(now);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].state, Some(State::Working));
        assert_eq!(sessions.read(now), read);
        assert!(sessions.read(now + RECENT * 2).is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(sessions.read(now).is_empty());
    }
}
