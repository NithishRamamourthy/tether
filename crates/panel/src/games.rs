//! The games that are installed here, as Steam and Epic have written them down. Everything in
//! those files is taken for a mere claim: nothing that they name is ever run. A game starts only
//! through the store, by its number or its checked names.

mod epic;
mod steam;
mod vdf;

use crate::actions::{Target, open};
use crate::message::Action;
use crate::source::{MAX_PICTURE, Source};
use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, SystemTime};

const MAX_FILE: u64 = 1 << 20;
const MAX_FILES: usize = 5000;
const MAX_NAME: usize = 120;
/// Longer than Windows needs to find out that a store is missing.
const FIRST_LOOK: Duration = Duration::from_millis(700);

#[derive(Clone, Debug, PartialEq)]
enum Store {
    Steam(u32),
    Epic(epic::Names),
}

#[derive(Clone, Debug, PartialEq)]
struct Game {
    name: String,
    store: Store,
}

impl Game {
    fn id(&self) -> String {
        match &self.store {
            Store::Steam(number) => format!("steam:{number}"),
            Store::Epic(names) => format!("epic:{}", names.app()),
        }
    }

    fn address(&self) -> String {
        match &self.store {
            Store::Steam(number) => steam::address(*number),
            Store::Epic(names) => names.address(),
        }
    }
}

/// A file with what tells whether it has changed.
type Seen = (PathBuf, Option<SystemTime>, u64);

/// Starts an address. Only the tests have another one.
type Start = fn(Target) -> Result<(), String>;

/// Finds the folder of Steam. It may be installed while the phone is here.
type Find = fn() -> Option<PathBuf>;

pub(crate) struct Games {
    find_steam: Find,
    steam: Option<PathBuf>,
    epic: PathBuf,
    start: Start,
    /// The files as they were when `games` was made from them.
    seen: Option<Vec<Seen>>,
    games: Vec<(Game, Option<PathBuf>)>,
}

impl Games {
    pub fn new() -> Self {
        Self::of(steam::folder, epic::folder(), start)
    }

    fn of(find_steam: Find, epic: PathBuf, start: Start) -> Self {
        Self {
            find_steam,
            steam: None,
            epic,
            start,
            seen: None,
            games: Vec::new(),
        }
    }

    /// Reads the files again only if one of them has changed.
    fn refresh(&mut self) {
        let mut seen = Vec::new();
        for library in self.steam.iter().flat_map(|steam| steam::libraries(steam)) {
            list(&library, &mut seen, |name| steam::number(name).is_some());
        }
        list(&self.epic, &mut seen, |name| {
            name.to_ascii_lowercase().ends_with(".item")
        });
        if self.seen.as_ref() != Some(&seen) {
            self.games = read_all(&seen)
                .into_iter()
                .map(|game| (game, None))
                .collect();
            self.seen = Some(seen);
        }
        // Steam fetches a picture later than the game.
        for (game, cover) in &mut self.games {
            if let (Some(steam), Store::Steam(number)) = (&self.steam, &game.store)
                && cover.as_ref().is_none_or(|file| !file.is_file())
            {
                *cover = steam::cover(steam, *number);
            }
        }
    }
}

impl Source for Games {
    fn read(&mut self) -> Value {
        if self.steam.is_none() {
            self.steam = (self.find_steam)();
        }
        if self.steam.is_none() && !self.epic.is_dir() {
            return Value::Null;
        }
        self.refresh();
        let games = self.games.iter().map(|(game, cover)| {
            let id = game.id();
            let store = match game.store {
                Store::Steam(_) => "Steam",
                Store::Epic(_) => "Epic",
            };
            let picture = cover.as_ref().map(|_| format!("games:{id}"));
            json!({ "id": id, "name": game.name, "store": store, "picture": picture })
        });
        games.collect()
    }

    fn act(&mut self, action: Action) -> Result<(), String> {
        let Action::Game(id) = action else {
            return Err("This cannot be done here".into());
        };
        self.refresh();
        let game = self.games.iter().find(|(game, _)| game.id() == id);
        let (game, _) = game.ok_or("This game is no longer on the PC")?;
        (self.start)(Target::address(game.address()))
    }

    fn picture(&mut self, name: &str) -> Option<Vec<u8>> {
        let id = name.strip_prefix("games:")?;
        let mut games = self.games.iter();
        let (_, cover) = games.find(|(game, _)| game.id() == id)?;
        let bytes = read(cover.as_ref()?, MAX_PICTURE as u64)?;
        let is_picture = bytes.starts_with(b"\xff\xd8\xff") || bytes.starts_with(b"\x89PNG\r\n");
        is_picture.then_some(bytes)
    }
}

/// On a thread of its own, because the shell wants another kind of COM than this one has.
fn start(target: Target) -> Result<(), String> {
    let (done, result) = channel();
    std::thread::Builder::new()
        .name("game".into())
        .spawn(move || done.send(open(&target)))
        .map_err(|_| "The PC could not start this")?;
    match result.recv_timeout(FIRST_LOOK) {
        Ok(result) => result.map_err(|_| "The PC could not start this game".into()),
        Err(RecvTimeoutError::Timeout) => Ok(()),
        Err(RecvTimeoutError::Disconnected) => Err("The PC could not start this".into()),
    }
}

fn list(folder: &Path, seen: &mut Vec<Seen>, wanted: impl Fn(&str) -> bool) {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let wanted = entries.filter(|entry| entry.file_name().to_str().is_some_and(&wanted));
    let space = MAX_FILES.saturating_sub(seen.len());
    seen.extend(wanted.take(space).filter_map(|entry| {
        let about = entry.metadata().ok()?;
        let is_fine = about.is_file() && about.len() <= MAX_FILE;
        is_fine.then(|| (entry.path(), about.modified().ok(), about.len()))
    }));
}

fn read_all(files: &[Seen]) -> Vec<Game> {
    let mut games: Vec<_> = files.iter().filter_map(|(path, ..)| game(path)).collect();
    games.sort_by_cached_key(|game| (game.name.to_lowercase(), game.id()));
    // A game that was moved may have left its old note behind.
    let mut ids = std::collections::BTreeSet::new();
    games.retain(|game| ids.insert(game.id()));
    games
}

fn game(path: &Path) -> Option<Game> {
    let file = path.file_name()?.to_str()?;
    let text = read_text(path)?;
    match steam::number(file) {
        Some(number) => steam::game(number, &text),
        None => epic::game(&text),
    }
}

/// Nothing if the file is longer: half of it would be worth nothing.
fn read(path: &Path, most: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = File::open(path).ok()?;
    file.take(most + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= most).then_some(bytes)
}

fn read_text(path: &Path) -> Option<String> {
    let bytes = read(path, MAX_FILE)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A name for one line on the phone.
fn name(text: &str) -> Option<String> {
    let clean = text.replace(char::is_control, " ");
    let words: Vec<_> = clean.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(MAX_NAME).collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn folder() -> PathBuf {
        std::env::temp_dir().join(format!("tether-games-{}", std::process::id()))
    }

    static STARTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn write_down(target: Target) -> Result<(), String> {
        STARTED.lock().unwrap().push(target.file);
        Ok(())
    }

    #[test]
    fn games_are_found_shown_and_started_by_their_id() {
        let place = folder();
        let _ = std::fs::remove_dir_all(&place);
        let (steam, epic) = (place.join("steam"), place.join("epic"));
        let (apps, other) = (
            steam.join("steamapps"),
            place.join("other").join("steamapps"),
        );
        let covers = steam.join("appcache").join("librarycache").join("20");
        for folder in [&apps, &other, &covers, &epic] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let app = |folder: &Path, id: u32, name: &str| {
            let text =
                format!(r#""AppState" {{ "appid" "{id}" "name" "{name}" "StateFlags" "4" }}"#);
            std::fs::write(folder.join(format!("appmanifest_{id}.acf")), text).unwrap();
        };
        app(&apps, 10, "zebra");
        app(&other, 20, "Apple");
        app(&other, 10, "zebra");
        let path = place.join("other").to_string_lossy().replace('\\', "\\\\");
        let text = format!(r#""libraryfolders" {{ "1" {{ "path" "{path}" }} }}"#);
        std::fs::write(apps.join("libraryfolders.vdf"), text).unwrap();
        let item = json!({"DisplayName": "Middle", "AppName": "M", "CatalogNamespace": "n",
            "CatalogItemId": "i", "bIsApplication": true});
        std::fs::write(epic.join("1.item"), item.to_string()).unwrap();
        std::fs::write(covers.join("library_600x900.jpg"), b"\xff\xd8\xff\xe0").unwrap();

        let mut games = Games::of(|| Some(folder().join("steam")), epic, write_down);
        assert_eq!(
            games.read(),
            json!([
                {"id": "steam:20", "name": "Apple", "store": "Steam", "picture": "games:steam:20"},
                {"id": "epic:M", "name": "Middle", "store": "Epic", "picture": null},
                {"id": "steam:10", "name": "zebra", "store": "Steam", "picture": null},
            ])
        );
        assert_eq!(games.picture("games:steam:20").unwrap().len(), 4);
        for name in ["games:steam:10", "games:../x", "games:", "steam:20"] {
            assert_eq!(games.picture(name), None, "{name}");
        }
        // Something else under the name of a picture stays here.
        std::fs::write(covers.join("library_600x900.jpg"), "secret").unwrap();
        assert_eq!(games.picture("games:steam:20"), None);

        for id in [
            "steam:30",
            "steam://rungameid/20",
            "epic:M?action=install",
            "",
        ] {
            assert!(games.act(Action::Game(id.into())).is_err(), "{id}");
        }
        assert!(STARTED.lock().unwrap().is_empty());
        games.act(Action::Game("steam:20".into())).unwrap();
        assert_eq!(*STARTED.lock().unwrap(), ["steam://rungameid/20"]);

        std::fs::remove_file(other.join("appmanifest_20.acf")).unwrap();
        assert!(games.act(Action::Game("steam:20".into())).is_err());
        assert_eq!(games.read().as_array().unwrap().len(), 2);
        std::fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn a_pc_without_stores_has_nothing_to_tell() {
        let none = std::env::temp_dir().join("tether-no-epic");
        assert_eq!(Games::of(|| None, none, write_down).read(), Value::Null);
    }

    #[test]
    fn names_fit_on_one_line() {
        assert_eq!(name(" a\n\u{0}b  c ").as_deref(), Some("a b c"));
        assert_eq!(name(&"ä".repeat(500)).unwrap().chars().count(), MAX_NAME);
        assert_eq!(name("\t"), None);
    }

    /// `cargo test -p panel -- --ignored --nocapture this_pc`
    #[test]
    #[ignore = "depends on what is installed"]
    fn this_pc() {
        let mut games = Games::new();
        let before = std::time::Instant::now();
        let count = games.read().as_array().map(Vec::len);
        let first = before.elapsed();
        let with_cover = games
            .games
            .iter()
            .filter(|(_, cover)| cover.is_some())
            .count();
        let before = std::time::Instant::now();
        games.read();
        println!(
            "Steam: {}, games: {count:?}, with cover: {with_cover}",
            games.steam.is_some()
        );
        println!("first read: {first:?}, again: {:?}", before.elapsed());
    }
}
