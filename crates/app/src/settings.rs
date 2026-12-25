//! What the window remembers, in a text file with one `name = value` per line.

use net::discovery::Kind;
use net::{Device, DeviceId};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::Path;

const FILE: &str = "settings.txt";
const ADDRESS: &str = "address.";
const NAME: &str = "name.";
const SEEN: &str = "seen.";
const KIND: &str = "kind.";
const SHARE: &str = "share";
const MAX_NAME: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub view_mbps: Option<u16>,
    pub view_fps: Option<u16>,
    pub av1: bool,
    pub windowed: bool,
    pub vsync: bool,
    pub sound: bool,
    pub view_only: bool,
    pub gamepads: bool,
    pub measurements: bool,
    pub swap_buttons: bool,
    pub reverse_scroll: bool,
    /// Send the Windows key, Alt+Tab and the like to the other device.
    pub windows_keys: bool,
    /// Let the other screen have this one's resolution while controlling it.
    pub match_screen: bool,
    pub clipboard: bool,
    /// Let paired devices view this one.
    pub share: bool,
    pub share_display: u32,
    pub share_fps: Option<u32>,
    pub share_mbps: Option<u32>,
    pub share_view_only: bool,
    pub share_clipboard: bool,
    /// Let paired phones use the panel.
    pub share_panel: bool,
    pub tray: bool,
    /// Where each paired device was last found, for networks where discovery cannot reach.
    pub addresses: BTreeMap<String, Vec<SocketAddr>>,
    /// What the user calls a device. Tailscale and the other side know only its own name.
    pub names: BTreeMap<String, String>,
    /// When each paired device was last there, in seconds since 1970.
    pub seen: BTreeMap<String, u64>,
    pub kinds: BTreeMap<String, Kind>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            view_mbps: None,
            view_fps: None,
            av1: false,
            windowed: false,
            vsync: false,
            sound: true,
            view_only: false,
            gamepads: true,
            measurements: false,
            swap_buttons: false,
            reverse_scroll: false,
            windows_keys: true,
            match_screen: false,
            clipboard: true,
            share: true,
            share_display: 0,
            share_fps: None,
            share_mbps: None,
            share_view_only: false,
            share_clipboard: true,
            share_panel: true,
            tray: true,
            addresses: BTreeMap::new(),
            names: BTreeMap::new(),
            seen: BTreeMap::new(),
            kinds: BTreeMap::new(),
        }
    }
}

/// Zero stands for no limit.
fn limit<T: ToString>(value: Option<T>) -> String {
    value.map_or("0".into(), |v| v.to_string())
}

fn read<T: std::str::FromStr>(text: &str, into: &mut T) {
    if let Ok(value) = text.parse() {
        *into = value;
    }
}

fn read_limit<T: std::str::FromStr + Default + PartialEq>(text: &str, into: &mut Option<T>) {
    if let Ok(value) = text.parse() {
        *into = Some(value).filter(|v| *v != T::default());
    }
}

impl Settings {
    /// A missing file gives the defaults, and so does each line that makes no sense.
    pub fn load(folder: &Path) -> std::io::Result<Self> {
        match std::fs::read_to_string(folder.join(FILE)) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        let temporary = folder.join("settings.tmp");
        std::fs::write(&temporary, self.to_text())?;
        std::fs::rename(temporary, folder.join(FILE))
    }

    fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let (name, value) = (name.trim(), value.trim());
            match name {
                "view_mbps" => read_limit(value, &mut all.view_mbps),
                "view_fps" => read_limit(value, &mut all.view_fps),
                "av1" => read(value, &mut all.av1),
                "windowed" => read(value, &mut all.windowed),
                "vsync" => read(value, &mut all.vsync),
                "sound" => read(value, &mut all.sound),
                "view_only" => read(value, &mut all.view_only),
                "gamepads" => read(value, &mut all.gamepads),
                "measurements" => read(value, &mut all.measurements),
                "swap_buttons" => read(value, &mut all.swap_buttons),
                "reverse_scroll" => read(value, &mut all.reverse_scroll),
                "windows_keys" => read(value, &mut all.windows_keys),
                "match_screen" => read(value, &mut all.match_screen),
                "clipboard" => read(value, &mut all.clipboard),
                "share" => read(value, &mut all.share),
                "share_display" => read(value, &mut all.share_display),
                "share_fps" => read_limit(value, &mut all.share_fps),
                "share_mbps" => read_limit(value, &mut all.share_mbps),
                "share_view_only" => read(value, &mut all.share_view_only),
                "share_clipboard" => read(value, &mut all.share_clipboard),
                "share_panel" => read(value, &mut all.share_panel),
                "tray" => read(value, &mut all.tray),
                _ => {
                    if let Some(id) = name.strip_prefix(ADDRESS) {
                        let addresses = value.split(',').filter_map(|a| a.parse().ok()).collect();
                        all.addresses.insert(id.into(), addresses);
                    } else if let Some(id) = name.strip_prefix(NAME) {
                        all.names.insert(id.into(), value.into());
                    } else if let Some(id) = name.strip_prefix(SEEN) {
                        all.seen.extend(value.parse().map(|at| (id.into(), at)));
                    } else if let Some(id) = name.strip_prefix(KIND) {
                        all.kinds
                            .extend(Kind::parse(value).map(|kind| (id.into(), kind)));
                    }
                }
            }
        }
        all
    }

    fn to_text(&self) -> String {
        let on = |on: bool| on.to_string();
        let mut text = String::new();
        for (key, value) in [
            ("view_mbps", limit(self.view_mbps)),
            ("view_fps", limit(self.view_fps)),
            ("av1", on(self.av1)),
            ("windowed", on(self.windowed)),
            ("vsync", on(self.vsync)),
            ("sound", on(self.sound)),
            ("view_only", on(self.view_only)),
            ("gamepads", on(self.gamepads)),
            ("measurements", on(self.measurements)),
            ("swap_buttons", on(self.swap_buttons)),
            ("reverse_scroll", on(self.reverse_scroll)),
            ("windows_keys", on(self.windows_keys)),
            ("match_screen", on(self.match_screen)),
            ("clipboard", on(self.clipboard)),
            ("share", on(self.share)),
            ("share_display", self.share_display.to_string()),
            ("share_fps", limit(self.share_fps)),
            ("share_mbps", limit(self.share_mbps)),
            ("share_view_only", on(self.share_view_only)),
            ("share_clipboard", on(self.share_clipboard)),
            ("share_panel", on(self.share_panel)),
            ("tray", on(self.tray)),
        ] {
            text += &format!("{key} = {value}\n");
        }
        for (id, addresses) in &self.addresses {
            let addresses: Vec<String> = addresses.iter().map(ToString::to_string).collect();
            text += &format!("{ADDRESS}{id} = {}\n", addresses.join(","));
        }
        for (id, name) in &self.names {
            text += &format!("{NAME}{id} = {name}\n");
        }
        for (id, at) in &self.seen {
            text += &format!("{SEEN}{id} = {at}\n");
        }
        for (id, kind) in &self.kinds {
            text += &format!("{KIND}{id} = {}\n", kind.word());
        }
        text
    }

    /// What to call a device here.
    pub fn name(&self, device: &Device) -> String {
        let own = self.names.get(&device.id.to_string());
        own.unwrap_or(&device.name).clone()
    }

    /// Gives a device another name here. Its own name, or none, undoes that.
    pub fn rename(&mut self, device: &Device, name: &str) {
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let name: String = name.trim().chars().take(MAX_NAME).collect();
        let id = device.id.to_string();
        if name.trim().is_empty() || name == device.name {
            self.names.remove(&id);
        } else {
            self.names.insert(id, name.trim().into());
        }
    }

    /// Whether the device was ever seen to offer its screen. Phones never do.
    pub fn is_viewable(&self, id: DeviceId) -> bool {
        self.addresses
            .get(&id.to_string())
            .is_some_and(|known| !known.is_empty())
    }

    pub fn forget(&mut self, id: DeviceId) {
        let id = id.to_string();
        self.addresses.remove(&id);
        self.names.remove(&id);
        self.seen.remove(&id);
        self.kinds.remove(&id);
    }

    /// Takes over what is known about devices, which changes while a page shows older settings.
    pub fn keep_devices_of(&mut self, other: &Self) {
        self.addresses = other.addresses.clone();
        self.names = other.names.clone();
        self.seen = other.seen.clone();
        self.kinds = other.kinds.clone();
    }

    /// Only what concerns being viewed. All those names start with `share`.
    pub fn share_text(&self) -> String {
        self.lines(|line| line.starts_with(SHARE))
    }

    /// Takes over what concerns being viewed, and keeps the rest.
    pub fn share_like(&mut self, text: &str) {
        let own = self.lines(|line| !line.starts_with(SHARE));
        let theirs = Self::parse(text).share_text();
        *self = Self::parse(&(own + &theirs));
    }

    fn lines(&self, wanted: impl Fn(&str) -> bool) -> String {
        let text = self.to_text();
        let wanted = text.lines().filter(|line| wanted(line));
        wanted.flat_map(|line| [line, "\n"]).collect()
    }

    /// The options of `tether view` that these settings stand for.
    pub fn view_options(&self) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for (on, option) in [
            (self.windowed, "--windowed"),
            (self.vsync, "--vsync"),
            (!self.sound, "--no-sound"),
            (self.view_only, "--view-only"),
            (!self.gamepads, "--no-gamepad"),
            (self.measurements, "--measurements"),
            (self.swap_buttons, "--swap-buttons"),
            (self.reverse_scroll, "--reverse-scroll"),
            (!self.windows_keys, "--keep-windows-keys"),
            (self.match_screen, "--match"),
            (!self.clipboard, "--no-clipboard"),
        ] {
            if on {
                all.push(option.into());
            }
        }
        if self.av1 {
            all.extend(["--codec".into(), "av1".into()]);
        }
        if let Some(mbps) = self.view_mbps {
            all.extend(["--mbps".into(), mbps.to_string()]);
        }
        if let Some(fps) = self.view_fps {
            all.extend(["--fps".into(), fps.to_string()]);
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_saving() {
        let mut settings = Settings {
            view_mbps: Some(60),
            view_fps: Some(120),
            av1: true,
            windowed: true,
            vsync: true,
            sound: false,
            view_only: true,
            gamepads: false,
            measurements: true,
            swap_buttons: true,
            reverse_scroll: true,
            windows_keys: false,
            match_screen: true,
            clipboard: false,
            share: false,
            share_display: 1,
            share_fps: Some(90),
            share_mbps: Some(20),
            share_view_only: true,
            share_clipboard: false,
            share_panel: false,
            tray: false,
            addresses: BTreeMap::new(),
            names: [("ab".into(), "My = PC é".into())].into(),
            seen: [("ab".into(), 1_798_000_000)].into(),
            kinds: [("ab".into(), Kind::Laptop)].into(),
        };
        settings.addresses.insert(
            "ab".into(),
            vec![([10, 0, 0, 1], 1).into(), ([10, 0, 0, 2], 2).into()],
        );
        assert_eq!(Settings::parse(&settings.to_text()), settings);
        let default = Settings::default();
        assert_eq!(Settings::parse(&default.to_text()), default);
    }

    #[test]
    fn names_are_cleaned_and_can_be_undone() {
        let device = Device {
            id: "ab".repeat(32).parse().unwrap(),
            name: "HAWK".into(),
        };
        let mut settings = Settings::default();
        settings.rename(&device, "  Gaming\nPC ");
        assert_eq!(settings.name(&device), "GamingPC");
        assert_eq!(Settings::parse(&settings.to_text()), settings);
        settings.rename(&device, " ");
        assert_eq!(settings.name(&device), "HAWK");
        settings.rename(&device, &"é".repeat(100));
        assert_eq!(settings.name(&device).chars().count(), MAX_NAME);
        settings.forget(device.id);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn sharing_can_be_taken_over_alone() {
        let theirs = Settings {
            share: false,
            share_display: 2,
            share_mbps: Some(20),
            vsync: true,
            ..Settings::default()
        };
        let mut own = Settings {
            sound: false,
            share_fps: Some(60),
            ..Settings::default()
        };
        own.addresses.insert("ab".into(), vec![]);
        // Whatever else is in the text must not count.
        own.share_like(&(theirs.share_text() + "tray = false\naddress.x = 1.2.3.4:5\nshare_fps"));
        let expected = Settings {
            sound: false,
            addresses: own.addresses.clone(),
            share: false,
            share_display: 2,
            share_mbps: Some(20),
            ..Settings::default()
        };
        assert_eq!(own, expected);
        assert!(!own.addresses.contains_key("x"));
        assert!(!theirs.share_text().contains("vsync"));
    }

    #[test]
    fn nonsense_leaves_the_default() {
        let settings = Settings::parse("sound = maybe\nview_mbps = -1\n\nunknown = 1\nvsync=true");
        let expected = Settings {
            vsync: true,
            ..Settings::default()
        };
        assert_eq!(settings, expected);
    }

    #[test]
    fn settings_become_options() {
        assert!(Settings::default().view_options().is_empty());
        let settings = Settings {
            av1: true,
            sound: false,
            gamepads: false,
            match_screen: true,
            clipboard: false,
            view_mbps: Some(20),
            ..Settings::default()
        };
        let options = settings.view_options().join(" ");
        assert_eq!(
            options,
            "--no-sound --no-gamepad --match --no-clipboard --codec av1 --mbps 20"
        );
        let settings = Settings {
            measurements: true,
            swap_buttons: true,
            reverse_scroll: true,
            windows_keys: false,
            view_fps: Some(60),
            ..Settings::default()
        };
        let options = settings.view_options().join(" ");
        assert_eq!(
            options,
            "--measurements --swap-buttons --reverse-scroll --keep-windows-keys --fps 60"
        );
    }
}
