//! What Steam has installed, from its own files.

use super::vdf::Vdf;
use super::{Game, Store, name, read_text};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::w;

const MAX_LIBRARIES: usize = 32;
/// The bit of `StateFlags` for a game that is complete. An update may still wait beside it.
const INSTALLED: u32 = 4;
/// Steamworks Common Redistributables, and SteamVR.
const NO_GAMES: [u32; 2] = [228_980, 250_820];

/// Where Steam is, if it is here.
pub fn folder() -> Option<PathBuf> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: a buffer with its size in bytes. The value gets a zero at its end.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let end = text.iter().position(|c| *c == 0)?;
    let path = String::from_utf16(&text[..end]).ok()?;
    let found = code == ERROR_SUCCESS && is_local(&path) && Path::new(&path).is_dir();
    found.then(|| path.into())
}

/// Steam's list is only a file. It must not make this PC talk to another one.
fn is_local(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

/// The file with all of Steam's libraries.
pub fn list(steam: &Path) -> PathBuf {
    steam.join("steamapps").join("libraryfolders.vdf")
}

/// The folders with Steam's notes on each game.
pub fn libraries(steam: &Path) -> Vec<PathBuf> {
    let text = read_text(&list(steam)).unwrap_or_default();
    let mut all = vec![steam.to_path_buf()];
    all.extend(other_libraries(&Vdf::parse(&text)));
    let mut seen = Vec::new();
    all.retain(|path| {
        let same = path.to_string_lossy().to_lowercase().replace('/', "\\");
        let same = same.trim_end_matches('\\').to_string();
        let is_new = !seen.contains(&same);
        seen.push(same);
        is_new
    });
    all.truncate(MAX_LIBRARIES);
    all.iter().map(|path| path.join("steamapps")).collect()
}

fn other_libraries(list: &Vdf) -> Vec<PathBuf> {
    let all = list.get("libraryfolders").map_or(&[][..], Vdf::children);
    let numbered = all.iter().filter(|(name, _)| name.parse::<u32>().is_ok());
    // Before 2021, each number had the path itself.
    let paths = numbered.filter_map(|(_, entry)| entry.text("path").or(entry.as_text()));
    paths
        .filter(|path| is_local(path))
        .map(PathBuf::from)
        .collect()
}

/// The number in `appmanifest_570.acf`.
pub fn number(file: &str) -> Option<u32> {
    let digits = file.strip_prefix("appmanifest_")?.strip_suffix(".acf")?;
    let plain = digits.bytes().all(|b| b.is_ascii_digit());
    let number = plain.then(|| digits.parse().ok()).flatten();
    number.filter(|number| *number != 0)
}

pub fn game(number: u32, manifest: &str) -> Option<Game> {
    let all = Vdf::parse(manifest);
    let app = all.get("AppState")?;
    let same = app.text("appid")?.parse() == Ok(number);
    let flags: u32 = app.text("StateFlags")?.parse().ok()?;
    let name = name(app.text("name")?)?;
    let is_game = same && flags & INSTALLED != 0 && !NO_GAMES.contains(&number) && !is_tool(&name);
    is_game.then_some(Game {
        name,
        store: Store::Steam(number),
    })
}

/// The files do not say what is a tool. The words after "Proton" are listed, because a game may
/// have that in its name too.
fn is_tool(name: &str) -> bool {
    let name = name.to_lowercase();
    let proton = name.strip_prefix("proton ").is_some_and(|rest| {
        let words = [
            "experimental",
            "hotfix",
            "next",
            "easyanticheat",
            "battleye",
        ];
        rest.starts_with(|c: char| c.is_ascii_digit()) || words.iter().any(|w| rest.starts_with(w))
    });
    let starts = ["steam linux runtime", "steamworks "];
    let ends = [" dedicated server", " sdk", " authoring tools"];
    proton
        || starts.iter().any(|start| name.starts_with(start))
        || ends.iter().any(|end| name.ends_with(end))
}

pub fn address(number: u32) -> String {
    format!("steam://rungameid/{number}")
}

/// The upright picture that Steam itself has kept. Newer versions put some of them one folder
/// deeper, with a name that nobody can guess.
pub fn cover(steam: &Path, number: u32) -> Option<PathBuf> {
    const NAMES: [&str; 2] = ["library_600x900.jpg", "library_capsule.jpg"];
    let cache = steam.join("appcache").join("librarycache");
    let old = cache.join(format!("{number}_{}", NAMES[0]));
    if old.is_file() {
        return Some(old);
    }
    let folder = cache.join(number.to_string());
    let mut folders = vec![folder.clone()];
    let inside = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .take(64);
    let inside = inside.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    folders.extend(inside.map(|entry| entry.path()));
    let mut files = NAMES
        .iter()
        .flat_map(|name| folders.iter().map(move |f| f.join(name)));
    files.find(|file| file.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, name: &str, flags: &str) -> String {
        format!(r#""AppState" {{ "appid" "{id}" "name" "{name}" "StateFlags" "{flags}" }}"#)
    }

    #[test]
    fn complete_games_are_listed() {
        let found = game(570, &manifest("570", " Lake\tRider ", "4")).unwrap();
        assert_eq!(found.name, "Lake Rider");
        assert_eq!(found.store, Store::Steam(570));
        // An update waits.
        assert!(game(570, &manifest("570", "Lake Rider", "6")).is_some());
        for (id, name, flags) in [
            ("570", "Lake Rider", "2"),
            ("570", "Lake Rider", "1026"),
            ("570", "Lake Rider", "-4"),
            ("571", "Lake Rider", "4"),
            ("570/../1", "Lake Rider", "4"),
            ("570", "", "4"),
        ] {
            assert_eq!(
                game(570, &manifest(id, name, flags)),
                None,
                "{id} {name} {flags}"
            );
        }
        assert_eq!(game(228_980, &manifest("228980", "Shared", "4")), None);
        assert_eq!(game(570, ""), None);
    }

    #[test]
    fn tools_are_left_out() {
        for name in [
            "Proton 9.0 (Beta)",
            "Proton Experimental",
            "Proton EasyAntiCheat Runtime",
            "Steam Linux Runtime 3.0 (sniper)",
            "Steamworks Common Redistributables",
            "Lake Rider Dedicated Server",
        ] {
            assert!(is_tool(name), "{name}");
        }
        for name in [
            "Proton Pulse",
            "Protonaut",
            "Steam Engine Story",
            "Server Room",
        ] {
            assert!(!is_tool(name), "{name}");
        }
    }

    #[test]
    fn both_kinds_of_library_lists_are_read() {
        let text = r#""libraryfolders" { "contentid" "7"
            "0" { "path" "C:\\Steam" } "1" { "path" "D:\\Games" "apps" { "570" "1" } }
            "2" "E:\\Old" "3" { "path" "\\\\server\\share" } "4" { "path" "..\\x" } "5" { } }"#;
        let paths = other_libraries(&Vdf::parse(text));
        assert_eq!(
            paths,
            [r"C:\Steam", r"D:\Games", r"E:\Old"].map(PathBuf::from)
        );
        assert!(other_libraries(&Vdf::parse("")).is_empty());
    }

    #[test]
    fn only_steams_names_have_a_number() {
        assert_eq!(number("appmanifest_570.acf"), Some(570));
        for name in [
            "appmanifest_.acf",
            "appmanifest_0.acf",
            "appmanifest_+5.acf",
            "appmanifest_99999999999.acf",
            "appmanifest_570.acf.tmp",
            "libraryfolders.vdf",
        ] {
            assert_eq!(number(name), None, "{name}");
        }
    }

    #[test]
    fn covers_are_found_in_all_layouts() {
        let steam = std::env::temp_dir().join(format!("tether-covers-{}", std::process::id()));
        let cache = steam.join("appcache").join("librarycache");
        let files = [
            cache.join("1_library_600x900.jpg"),
            cache.join("2").join("library_600x900.jpg"),
            cache.join("3").join("0a1b").join("library_600x900.jpg"),
            cache.join("4").join("0a1b").join("library_capsule.jpg"),
        ];
        for (number, file) in (1..).zip(&files) {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
            assert_eq!(cover(&steam, number).as_ref(), Some(file));
        }
        assert_eq!(cover(&steam, 5), None);
        std::fs::remove_dir_all(steam).unwrap();
    }
}
