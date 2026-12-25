//! Claude and Codex: what is left of their limits, and which sessions run. It reads what those
//! programs leave on this PC, and asks `codex` itself. Titles, prompts, whole paths and sign-ins
//! are never kept, so they cannot reach the phone.

mod claude;
mod codex;
mod codex_sessions;

use crate::source::Source;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_SESSIONS: usize = 20;

pub(crate) struct Ai {
    claude: claude::Claude,
    codex_sessions: codex_sessions::Sessions,
    folder: PathBuf,
}

impl Ai {
    pub fn new() -> Self {
        let home = place("USERPROFILE");
        Self {
            claude: claude::Claude::new(&home, &tether_folder()),
            codex_sessions: codex_sessions::Sessions::new(codex_home().join("sessions")),
            folder: tether_folder(),
        }
    }
}

impl Source for Ai {
    fn read(&mut self) -> Value {
        let now = SystemTime::now();
        let mut sessions = self.claude.sessions();
        sessions.extend(self.codex_sessions.read(now));
        json!({
            "claude": self.claude.limits(seconds(now)),
            "codex": codex::limits(&self.folder, seconds(now)),
            "sessions": in_order(sessions),
        })
    }
}

/// A folder that Windows names in the environment. Without it nothing is found, which is right.
fn place(variable: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(PathBuf::new, PathBuf::from)
}

fn tether_folder() -> PathBuf {
    match std::env::var_os("TETHER_FOLDER") {
        Some(folder) => folder.into(),
        None => place("LOCALAPPDATA").join("Tether"),
    }
}

fn codex_home() -> PathBuf {
    match std::env::var_os("CODEX_HOME") {
        Some(folder) => folder.into(),
        None => place("USERPROFILE").join(".codex"),
    }
}

/// How much of one time window is used up.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Limit {
    name: String,
    percent: u8,
    /// Seconds since 1970.
    resets: Option<u64>,
}

/// What the phone is told about one of the two.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Limits {
    limits: Vec<Limit>,
    read: Option<u64>,
    note: Option<String>,
}

impl Limits {
    fn none(note: &str) -> Self {
        Self {
            limits: Vec::new(),
            read: None,
            note: Some(note.into()),
        }
    }
}

/// In the order in which they matter to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Waiting,
    Working,
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Session {
    name: String,
    tool: &'static str,
    /// Nothing if the program uses a word that we do not know.
    state: Option<State>,
}

fn in_order(mut sessions: Vec<Session>) -> Vec<Session> {
    sessions.sort_by(|a, b| {
        let key = |s: &Session| (s.state.is_none(), s.state);
        key(a)
            .cmp(&key(b))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.tool.cmp(b.tool))
    });
    sessions.truncate(MAX_SESSIONS);
    sessions
}

/// Only the last part of the project's folder. A worktree lies inside the project that it is of,
/// and its own name may tell what the session is about.
fn project_name(folder: &str) -> Option<String> {
    let parts: Vec<&str> = folder
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let end = parts
        .windows(2)
        .position(|pair| pair[0].starts_with('.') && pair[1] == "worktrees")
        .unwrap_or(parts.len());
    let name: String = parts[..end]
        .last()?
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    let name = name.trim();
    // A drive is not a name.
    (!name.is_empty() && !name.ends_with(':')).then(|| name.to_owned())
}

fn percent(number: f64) -> Option<u8> {
    number
        .is_finite()
        .then(|| number.clamp(0.0, 100.0).round() as u8)
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_name_of_the_project_is_left_of_a_folder() {
        for (folder, name) in [
            (r"D:\Work\Example", Some("Example")),
            (r"D:\Work\Example\", Some("Example")),
            ("/home/someone/example", Some("example")),
            (
                r"D:\Work\Example\.claude\worktrees\secret-plan",
                Some("Example"),
            ),
            (r"D:\", None),
            ("", None),
        ] {
            assert_eq!(project_name(folder).as_deref(), name, "{folder}");
        }
        assert_eq!(project_name(&"x".repeat(500)).unwrap().len(), 60);
    }

    #[test]
    fn those_that_wait_for_the_user_come_first() {
        let session = |name: &str, state| Session {
            name: name.into(),
            tool: "Claude",
            state,
        };
        let sorted = in_order(vec![
            session("a", None),
            session("b", Some(State::Done)),
            session("c", Some(State::Working)),
            session("d", Some(State::Waiting)),
        ]);
        let names: String = sorted.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, "dcba");
        assert_eq!(
            serde_json::to_value(&sorted[0]).unwrap(),
            json!({"name": "d", "tool": "Claude", "state": "waiting"})
        );
    }

    /// Prints only what the phone would get, for a look by hand.
    #[test]
    #[ignore = "reads the files of the user of this PC and starts codex"]
    fn on_this_pc() {
        let mut ai = Ai::new();
        ai.read();
        std::thread::sleep(Duration::from_secs(12));
        println!("{:#}", ai.read());
    }
}
