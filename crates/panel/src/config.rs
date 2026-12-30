//! What the user of this PC allows, and their shortcuts. Only the window writes it.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

const FILE: &str = "panel.json";

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    /// Media, volumes and the microphone.
    pub sound: bool,
    /// Lock and screen off.
    pub lock: bool,
    /// Sleep, restart and shut down.
    pub power: bool,
    /// Claude and Codex.
    pub ai: bool,
    pub discord: bool,
    /// The user's own Discord application. Its secret is kept apart, encrypted.
    pub discord_id: String,
    pub shortcuts: Vec<Shortcut>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sound: true,
            lock: true,
            power: false,
            ai: false,
            discord: false,
            discord_id: String::new(),
            shortcuts: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Shortcut {
    /// All that a phone ever sends.
    pub id: String,
    pub name: String,
    /// One of [`ICONS`].
    pub icon: String,
    pub steps: Vec<Step>,
}

/// The phone has a drawing for each.
pub const ICONS: [&str; 12] = [
    "star", "code", "web", "folder", "shot", "cup", "mic", "play", "game", "mail", "file", "gear",
];

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// A program, a file, a folder or a web page.
    Open(String),
    /// Such as `Ctrl+Shift+S`.
    Keys(String),
    Text(String),
    /// Milliseconds.
    Wait(u32),
}

impl Config {
    /// A missing file gives the defaults. A damaged one is an error, so that nothing overwrites it.
    pub fn load(folder: &Path) -> io::Result<Self> {
        match std::fs::read(folder.join(FILE)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        replace(&folder.join("panel.tmp"), &folder.join(FILE), &bytes)
    }
}

/// Writes `temporary` and gives it the name of `file`. The bytes go to the disk first, or a power
/// cut could leave the name without them.
pub(crate) fn replace(temporary: &Path, file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut new = std::fs::File::create(temporary)?;
    io::Write::write_all(&mut new, bytes)?;
    new.sync_all()?;
    drop(new);
    std::fs::rename(temporary, file)
}

/// The configuration as it is now, for all sources.
pub struct Current {
    folder: PathBuf,
    /// With the time that the file had.
    known: Mutex<(Option<SystemTime>, Config)>,
}

impl Current {
    pub fn new(folder: PathBuf) -> Self {
        // What is allowed by default counts only once the file has been looked at.
        let nothing = Config {
            sound: false,
            lock: false,
            ..Config::default()
        };
        let known = Mutex::new((Some(SystemTime::UNIX_EPOCH), nothing));
        Self { folder, known }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn get(&self) -> Config {
        let time = std::fs::metadata(self.folder.join(FILE)).and_then(|m| m.modified());
        let time = time.ok();
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if known.0 != time
            && let Ok(config) = Config::load(&self.folder)
        {
            *known = (time, config);
        }
        known.1.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_survives_saving_and_a_damaged_file_is_told() {
        let folder = std::env::temp_dir().join(format!("tether-panel-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let config = Config {
            ai: true,
            shortcuts: vec![Shortcut {
                id: "a".into(),
                name: "Work".into(),
                icon: "star".into(),
                steps: vec![Step::Open("https://example.com".into()), Step::Wait(200)],
            }],
            ..Config::default()
        };
        config.save(&folder).unwrap();
        assert_eq!(Config::load(&folder).unwrap(), config);
        let current = Current::new(folder.clone());
        assert_eq!(current.get(), config);
        std::fs::write(folder.join(FILE), "{").unwrap();
        assert!(Config::load(&folder).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(Config::load(&folder).unwrap(), Config::default());
    }
}
