//! Claude's limits and sessions, from files that Claude writes by itself. None of this is
//! documented except the shape of `claude-limits.json`, so anything unexpected counts as "not
//! known". The file with Claude's sign-in is never opened.

use super::{Limit, Limits, Session, State, percent, place, project_name, seconds};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

const NOTE: &str = "The Claude desktop app does not tell its limits";
const HOUR: u64 = 3600;
const MAX_SESSION_FILE: u64 = 64 << 10;
const MAX_LIMITS_FILE: u64 = 16 << 20;

type Parse = fn(&[u8], SystemTime) -> Option<Reading>;

pub(super) struct Claude {
    folder: PathBuf,
    files: Vec<Watched>,
}

impl Claude {
    pub fn new(home: &Path, tether: &Path) -> Self {
        let own = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        let state = own.as_deref().unwrap_or(home).join(".claude.json");
        let mut files = vec![
            Watched::new(tether.join("claude-limits.json"), status_line),
            Watched::new(state, cached_usage),
        ];
        files.extend(
            app_folders()
                .into_iter()
                .map(|folder| Watched::new(folder.join("plan-usage-history.json"), history)),
        );
        Self {
            folder: own.unwrap_or_else(|| home.join(".claude")),
            files,
        }
    }

    /// Nothing if there is no Claude on this PC.
    pub fn limits(&mut self, now: u64) -> Option<Limits> {
        let readings: Vec<Reading> = self.files.iter_mut().filter_map(Watched::read).collect();
        if readings.is_empty() && !self.folder.is_dir() {
            return None;
        }
        Some(newest(readings, now).unwrap_or_else(|| Limits::none(NOTE)))
    }

    pub fn sessions(&self) -> Vec<Session> {
        let Ok(files) = std::fs::read_dir(self.folder.join("sessions")) else {
            return Vec::new();
        };
        files
            .flatten()
            .map(|file| file.path())
            .filter(|path| is_status_file(path))
            .take(200)
            .filter_map(|path| read_small(&path, MAX_SESSION_FILE))
            .filter_map(|bytes| serde_json::from_slice::<Status>(&bytes).ok())
            .filter(Status::runs)
            .filter_map(Status::into_session)
            .collect()
    }
}

/// Where the desktop app keeps its data, depending on its version. The folder also holds its
/// sign-in, so only one file in it is ever opened, by its exact name.
fn app_folders() -> Vec<PathBuf> {
    let local = place("LOCALAPPDATA");
    let inside = |parent: PathBuf, rest: &str| -> Vec<PathBuf> {
        let Ok(folders) = std::fs::read_dir(parent) else {
            return Vec::new();
        };
        folders
            .flatten()
            .filter(|f| {
                let name = f.file_name().to_string_lossy().to_lowercase();
                name.starts_with("claude_")
            })
            .map(|f| f.path().join(rest))
            .collect()
    };
    let mut folders = inside(local.join("Claude-Data"), "");
    folders.extend(inside(local.join("Packages"), r"LocalCache\Roaming\Claude"));
    folders.push(place("APPDATA").join("Claude"));
    folders
}

/// The file next to it, with the same number and another ending, is a key.
fn is_status_file(path: &Path) -> bool {
    let number = path.file_stem().and_then(|name| name.to_str());
    path.extension().is_some_and(|ending| ending == "json")
        && number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn read_small(path: &Path, limit: u64) -> Option<Vec<u8>> {
    if std::fs::metadata(path).ok()?.len() > limit {
        return None;
    }
    std::fs::read(path).ok()
}

/// A file that is read again only after it has changed.
struct Watched {
    path: PathBuf,
    parse: Parse,
    time: Option<SystemTime>,
    known: Option<Reading>,
}

impl Watched {
    fn new(path: PathBuf, parse: Parse) -> Self {
        Self {
            path,
            parse,
            time: None,
            known: None,
        }
    }

    fn read(&mut self) -> Option<Reading> {
        let time = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        if time != self.time {
            self.time = time;
            self.known = time.and_then(|time| {
                let bytes = read_small(&self.path, MAX_LIMITS_FILE)?;
                (self.parse)(&bytes, time)
            });
        }
        self.known.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Window {
    FiveHours,
    Week,
}

impl Window {
    fn name(self) -> &'static str {
        match self {
            Self::FiveHours => "5 hours",
            Self::Week => "Week",
        }
    }

    /// How long a percentage tells something if nobody knows when the window ends.
    fn lasts(self) -> u64 {
        match self {
            Self::FiveHours => 5 * HOUR,
            Self::Week => 24 * HOUR,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Used {
    window: Window,
    percent: u8,
    resets: Option<u64>,
}

/// What one file says, and when that was true.
#[derive(Clone, Debug, PartialEq)]
struct Reading {
    read: u64,
    used: Vec<Used>,
}

/// The newest file that still says something. Windows that have ended since are left out: their
/// percentage would be wrong.
fn newest(mut readings: Vec<Reading>, now: u64) -> Option<Limits> {
    for reading in &mut readings {
        // A clock that was set back.
        reading.read = reading.read.min(now);
        let age = now - reading.read;
        reading.used.retain(|used| match used.resets {
            Some(resets) => resets > now,
            None => age < used.window.lasts(),
        });
    }
    readings.retain(|reading| !reading.used.is_empty());
    readings.sort_by_key(|reading| std::cmp::Reverse(reading.read));
    let (first, older) = readings.split_first()?;
    let limits = first.used.iter().map(|used| Limit {
        name: used.window.name().into(),
        percent: used.percent,
        // The desktop app's own file has no such times. A window that an older file knows and
        // that has not ended is still the same one.
        resets: used.resets.or_else(|| {
            let mut all = older.iter().flat_map(|reading| &reading.used);
            all.find(|other| other.window == used.window)?.resets
        }),
    });
    Some(Limits {
        limits: limits.collect(),
        read: Some(first.read),
        note: None,
    })
}

/// `rate_limits` as Claude Code documents it for a status line command, with the `time` at which
/// the command got it. Something may write this file for us one day.
fn status_line(bytes: &[u8], changed: SystemTime) -> Option<Reading> {
    let all: Value = serde_json::from_slice(bytes).ok()?;
    let limits = all.get("rate_limits").unwrap_or(&all);
    Some(Reading {
        read: all
            .get("time")
            .and_then(point_in_time)
            .unwrap_or_else(|| seconds(changed)),
        used: both(limits, "used_percentage"),
    })
}

/// What Claude Code itself remembers from the last time that it showed the limits.
fn cached_usage(bytes: &[u8], _changed: SystemTime) -> Option<Reading> {
    /// Everything else in this file is skipped while it is read.
    #[derive(Deserialize)]
    struct File {
        #[serde(rename = "cachedUsageUtilization")]
        cached: Cached,
    }
    #[derive(Deserialize)]
    struct Cached {
        #[serde(rename = "fetchedAtMs")]
        fetched: u64,
        utilization: Value,
    }
    let cached = serde_json::from_slice::<File>(bytes).ok()?.cached;
    Some(Reading {
        read: cached.fetched / 1000,
        used: both(&cached.utilization, "utilization"),
    })
}

fn both(limits: &Value, key: &str) -> Vec<Used> {
    [
        ("five_hour", Window::FiveHours),
        ("seven_day", Window::Week),
    ]
    .into_iter()
    .filter_map(|(name, window)| {
        let limit = limits.get(name)?;
        Some(Used {
            window,
            percent: percent(limit.get(key)?.as_f64()?)?,
            resets: limit.get("resets_at").and_then(point_in_time),
        })
    })
    .collect()
}

/// The desktop app notes the percentages while it runs, about every 15 minutes at best.
fn history(bytes: &[u8], _changed: SystemTime) -> Option<Reading> {
    #[derive(Deserialize)]
    struct File {
        samples: Vec<Value>,
    }
    let samples = serde_json::from_slice::<File>(bytes).ok()?.samples;
    let time = |sample: &Value| sample.get("t").and_then(Value::as_u64);
    let last = samples.iter().max_by_key(|sample| time(sample))?;
    let used = [("fh", Window::FiveHours), ("sd", Window::Week)]
        .into_iter()
        .filter_map(|(key, window)| {
            Some(Used {
                window,
                percent: percent(last.get("u")?.get(key)?.as_f64()?)?,
                resets: None,
            })
        });
    Some(Reading {
        read: time(last)? / 1000,
        used: used.collect(),
    })
}

/// Seconds since 1970, or a text such as `2026-01-31T12:00:00.5+00:00`.
fn point_in_time(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_f64() {
        return (number > 0.0).then_some(number as u64);
    }
    let text = value.as_str()?;
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let zone = text
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let ahead = match zone.as_bytes().first() {
        None | Some(b'Z' | b'z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let hours: i64 = zone.get(1..3)?.parse().ok()?;
            let minutes: i64 = zone.get(4..6)?.parse().ok()?;
            (hours * 60 + minutes) * if *sign == b'+' { 60 } else { -60 }
        }
        Some(_) => return None,
    };
    // Days since 1970, with years that begin in March, so that a leap day comes last.
    let years = if month < 3 { year - 1 } else { year };
    let months = (month + 9) % 12;
    let days = years * 365 + years / 4 - years / 100 + years / 400 + (months * 153 + 2) / 5 + day
        - 1
        - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second - ahead).ok()
}

/// The parts of a session's file that we need. It also has a title, which is not read.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    pid: u32,
    cwd: String,
    status: Option<String>,
    waiting_for: Option<Value>,
    /// When the process began, as Windows counts it.
    proc_start: Option<Value>,
}

impl Status {
    /// A file stays behind if Claude did not end well, and Windows uses numbers again.
    fn runs(&self) -> bool {
        let Some(began) = process_start(self.pid) else {
            return false;
        };
        let noted = self.proc_start.as_ref().and_then(|value| match value {
            Value::String(text) => text.parse::<u64>().ok(),
            other => other.as_u64(),
        });
        // Two seconds, in steps of 100 ns.
        noted.is_none_or(|noted| noted.abs_diff(began) < 20_000_000)
    }

    fn into_session(self) -> Option<Session> {
        Some(Session {
            name: project_name(&self.cwd)?,
            tool: "Claude",
            state: self.state(),
        })
    }

    fn state(&self) -> Option<State> {
        if self.waiting_for.as_ref().is_some_and(|v| !v.is_null()) {
            return Some(State::Waiting);
        }
        match self.status.as_deref()? {
            "busy" | "working" | "running" | "shell" => Some(State::Working),
            "waiting" => Some(State::Waiting),
            "idle" | "done" => Some(State::Done),
            _ => None,
        }
    }
}

/// Nothing if no such process runs.
fn process_start(pid: u32) -> Option<u64> {
    // SAFETY: the handle is closed below, once, and the outputs are valid locals.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut code = 0;
        let mut times = [FILETIME::default(); 4];
        let [began, ended, kernel, user] = &mut times;
        let known = GetExitCodeProcess(process, &mut code).is_ok()
            && GetProcessTimes(process, began, ended, kernel, user).is_ok();
        let _ = CloseHandle(process);
        (known && code == STILL_ACTIVE.0 as u32)
            .then(|| u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_800_000_000;

    fn bytes(value: Value) -> Vec<u8> {
        serde_json::to_vec(&value).unwrap()
    }

    fn used(window: Window, percent: u8, resets: Option<u64>) -> Used {
        Used {
            window,
            percent,
            resets,
        }
    }

    #[test]
    fn times_are_understood() {
        for (text, time) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:00.123456+00:00", 951_825_600),
            ("2026-01-01T01:30:00+01:30", 1_767_225_600),
            ("2025-12-31T23:00:00-01:00", 1_767_225_600),
        ] {
            assert_eq!(point_in_time(&json!(text)), Some(time), "{text}");
        }
        assert_eq!(point_in_time(&json!(1_738_425_600)), Some(1_738_425_600));
        for wrong in [
            json!("soon"),
            json!(""),
            json!("2026-13-01T00:00:00Z"),
            json!(null),
        ] {
            assert_eq!(point_in_time(&wrong), None);
        }
    }

    #[test]
    fn each_file_is_understood() {
        let read = status_line(
            &bytes(json!({"time": NOW, "rate_limits": {
                "five_hour": {"used_percentage": 23.5, "resets_at": NOW + 60},
                "seven_day": {"used_percentage": 41.2}}})),
            SystemTime::now(),
        );
        let expected = Reading {
            read: NOW,
            used: vec![
                used(Window::FiveHours, 24, Some(NOW + 60)),
                used(Window::Week, 41, None),
            ],
        };
        assert_eq!(read, Some(expected));

        let read = cached_usage(
            &bytes(json!({"other": {"private": 1}, "cachedUsageUtilization": {
                "fetchedAtMs": NOW * 1000,
                "utilization": {"seven_day": {"utilization": 63,
                    "resets_at": "2000-02-29T12:00:00+00:00"}, "five_hour": null}}})),
            SystemTime::now(),
        );
        let expected = Reading {
            read: NOW,
            used: vec![used(Window::Week, 63, Some(951_825_600))],
        };
        assert_eq!(read, Some(expected));

        let read = history(
            &bytes(json!({"version": 2, "samples": [
                {"t": NOW * 1000, "u": {"fh": 64, "sd": 22}},
                {"t": 5, "u": {"fh": 1, "sd": 1}}]})),
            SystemTime::now(),
        );
        let expected = Reading {
            read: NOW,
            used: vec![
                used(Window::FiveHours, 64, None),
                used(Window::Week, 22, None),
            ],
        };
        assert_eq!(read, Some(expected));
    }

    #[test]
    fn other_content_is_not_known() {
        for text in [
            "",
            "{",
            "[]",
            "{}",
            r#"{"samples":[]}"#,
            r#"{"samples":[1]}"#,
        ] {
            assert_eq!(cached_usage(text.as_bytes(), SystemTime::now()), None);
            assert_eq!(history(text.as_bytes(), SystemTime::now()), None);
        }
        let empty = status_line(b"{}", SystemTime::now()).unwrap();
        assert!(newest(vec![empty], NOW).is_none());
    }

    #[test]
    fn windows_that_ended_are_left_out() {
        let old = Reading {
            read: NOW - 11 * 24 * HOUR,
            used: vec![used(Window::Week, 63, Some(NOW - 1))],
        };
        assert_eq!(newest(vec![old], NOW), None);
        let app = Reading {
            read: NOW - 11 * HOUR,
            used: vec![
                used(Window::FiveHours, 64, None),
                used(Window::Week, 22, None),
            ],
        };
        let limits = newest(vec![app], NOW).unwrap();
        assert_eq!(limits.limits.len(), 1);
        assert_eq!(limits.limits[0].name, "Week");
        assert_eq!(limits.read, Some(NOW - 11 * HOUR));
    }

    #[test]
    fn the_newest_wins_and_borrows_the_time_of_the_reset() {
        let app = Reading {
            read: NOW - 60,
            used: vec![used(Window::FiveHours, 30, None)],
        };
        let code = Reading {
            read: NOW - HOUR,
            used: vec![used(Window::FiveHours, 10, Some(NOW + HOUR))],
        };
        let limits = newest(vec![code, app], NOW).unwrap();
        assert_eq!(limits.limits[0].percent, 30);
        assert_eq!(limits.limits[0].resets, Some(NOW + HOUR));
    }

    #[test]
    fn sessions_are_those_whose_process_runs() {
        let home = std::env::temp_dir().join(format!("tether-claude-{}", std::process::id()));
        let folder = home.join("sessions");
        std::fs::create_dir_all(&folder).unwrap();
        let own = std::process::id();
        let began = process_start(own).unwrap();
        let write = |name: &str, value: Value| {
            std::fs::write(folder.join(name), bytes(value)).unwrap();
        };
        write(
            "1.json",
            json!({"pid": own, "procStart": began.to_string(), "cwd": r"D:\Work\Example",
                "status": "busy", "name": "a private title"}),
        );
        write(
            "2.json",
            json!({"pid": own, "cwd": "/x/Two", "status": "idle"}),
        );
        write(
            "3.json",
            json!({"pid": own, "procStart": "5", "cwd": "/x/Reused", "status": "busy"}),
        );
        write(
            "4.json",
            json!({"pid": 4_000_000_001_u32, "cwd": "/x/Gone", "status": "busy"}),
        );
        write(
            "notes.json",
            json!({"pid": own, "cwd": "/x/Other", "status": "busy"}),
        );
        std::fs::write(folder.join("5.json"), "{").unwrap();
        let claude = Claude {
            folder: home.clone(),
            files: Vec::new(),
        };
        let mut sessions = claude.sessions();
        sessions.sort_by(|a, b| a.name.cmp(&b.name));
        std::fs::remove_dir_all(&home).unwrap();
        let told = serde_json::to_string(&sessions).unwrap();
        assert_eq!(
            told,
            r#"[{"name":"Example","tool":"Claude","state":"working"},{"name":"Two","tool":"Claude","state":"done"}]"#
        );
    }

    #[test]
    fn states_have_our_words() {
        let state = |value: Value| serde_json::from_value::<Status>(value).unwrap().state();
        let base = json!({"pid": 1, "cwd": "x"});
        assert_eq!(state(base.clone()), None);
        let with = |key: &str, word: Value| {
            let mut value = base.clone();
            value[key] = word;
            value
        };
        assert_eq!(
            state(with("status", json!("waiting"))),
            Some(State::Waiting)
        );
        assert_eq!(state(with("status", json!("later"))), None);
        assert_eq!(
            state(with("waitingFor", json!("you"))),
            Some(State::Waiting)
        );
    }
}
