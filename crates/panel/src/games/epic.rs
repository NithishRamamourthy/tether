//! What the Epic Games Launcher has installed, from its own files.

use super::{Game, Store, name};
use serde::Deserialize;
use std::path::PathBuf;

/// The three names that the launcher knows a game by.
#[derive(Clone, Debug, PartialEq)]
pub struct Names {
    namespace: String,
    item: String,
    app: String,
}

impl Names {
    /// They become part of an address, so they may have only what cannot mean anything there.
    fn new(namespace: &str, item: &str, app: &str) -> Option<Self> {
        let is_plain = |part: &str| {
            let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
            (1..=128).contains(&part.len()) && part.bytes().all(plain)
        };
        [namespace, item, app]
            .into_iter()
            .all(is_plain)
            .then(|| Self {
                namespace: namespace.into(),
                item: item.into(),
                app: app.into(),
            })
    }

    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn address(&self) -> String {
        format!(
            "com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
            self.namespace, self.item, self.app
        )
    }
}

pub fn folder() -> PathBuf {
    let data = std::env::var_os("ProgramData").map(PathBuf::from);
    let data = data.filter(|path| path.is_absolute());
    data.unwrap_or_else(|| r"C:\ProgramData".into())
        .join(r"Epic\EpicGamesLauncher\Data\Manifests")
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Item {
    display_name: String,
    catalog_namespace: String,
    catalog_item_id: String,
    app_name: String,
    main_game_app_name: String,
    app_categories: Vec<String>,
    #[serde(rename = "bIsIncompleteInstall")]
    is_incomplete: bool,
    #[serde(rename = "bIsApplication")]
    is_application: Option<bool>,
}

pub fn game(manifest: &str) -> Option<Game> {
    let item: Item = serde_json::from_str(manifest.trim_start_matches('\u{feff}')).ok()?;
    let is_a = |category: &str| {
        let mut all = item.app_categories.iter();
        all.any(|c| c.eq_ignore_ascii_case(category))
    };
    // An addition names the game that it belongs to.
    let is_addition = is_a("addons")
        || !item.main_game_app_name.is_empty() && item.main_game_app_name != item.app_name;
    // The engine and its plugins are here too.
    let is_game = item.app_categories.is_empty() || is_a("games");
    if item.is_incomplete || item.is_application == Some(false) || is_addition || !is_game {
        return None;
    }
    let names = Names::new(
        &item.catalog_namespace,
        &item.catalog_item_id,
        &item.app_name,
    )?;
    Some(Game {
        name: name(&item.display_name)?,
        store: Store::Epic(names),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn with(change: Value) -> Option<Game> {
        let mut item = json!({
            "FormatVersion": 0, "bIsIncompleteInstall": false, "bIsApplication": true,
            "LaunchExecutable": "x.exe", "DisplayName": "Lake Rider",
            "InstallLocation": "D:\\Games\\Lake", "AppCategories": ["public", "games", "applications"],
            "CatalogNamespace": "ns1", "CatalogItemId": "item-2", "AppName": "Lake_3",
            "MainGameAppName": "Lake_3",
        });
        for (key, value) in change.as_object().unwrap() {
            item[key] = value.clone();
        }
        game(&item.to_string())
    }

    #[test]
    fn a_game_starts_through_the_launcher() {
        let game = with(json!({})).unwrap();
        assert_eq!(game.name, "Lake Rider");
        assert_eq!(game.id(), "epic:Lake_3");
        assert_eq!(
            game.address(),
            "com.epicgames.launcher://apps/ns1%3Aitem-2%3ALake_3?action=launch&silent=true"
        );
        // Older launchers do not write all of this.
        assert!(with(json!({"AppCategories": [], "MainGameAppName": ""})).is_some());
    }

    #[test]
    fn everything_else_is_left_out() {
        for change in [
            json!({"bIsIncompleteInstall": true}),
            json!({"bIsApplication": false}),
            json!({"AppCategories": ["addons", "games"]}),
            json!({"AppCategories": ["engines"]}),
            json!({"MainGameAppName": "Other"}),
            json!({"AppName": "a?action=install"}),
            json!({"AppName": "a/../b"}),
            json!({"AppName": "a%3Ab"}),
            json!({"AppName": ""}),
            json!({"CatalogItemId": "a b"}),
            json!({"CatalogNamespace": "a".repeat(129)}),
            json!({"DisplayName": "\u{0}\n"}),
            json!({"DisplayName": 5}),
        ] {
            assert_eq!(with(change.clone()), None, "{change}");
        }
        for text in ["", "{", "[]", "null", "{}"] {
            assert_eq!(game(text), None);
        }
    }
}
