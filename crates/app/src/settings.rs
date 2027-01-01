//! What the window remembers, in a text file with one `name = value` per line.

use mouse::Side;
use net::discovery::Kind;
use net::{Device, DeviceId};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::Path;

const FILE: &str = "settings.txt";
const ADDRESS: &str = "address.";
const NAME: &str = "name.";
/// Begins like [`SHARE`], because whoever shares the screen has to know it.
const NOT: &str = "share_not.";
const SEEN: &str = "seen.";
const KIND: &str = "kind.";
const SIDE: &str = "side.";
const SHARE: &str = "share";
const MAX_NAME: usize = 40;

/// What to use the other device for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Purpose {
    /// One mouse and keyboard for both.
    Mouse,
    /// This screen extends the other one's desktop.
    #[default]
    SecondMonitor,
    Control,
}

const PURPOSES: [(&str, Purpose); 3] = [
    ("mouse", Purpose::Mouse),
    ("second monitor", Purpose::SecondMonitor),
    ("control", Purpose::Control),
];
const SIDES: [(&str, Side); 4] = [
    ("left", Side::Left),
    ("right", Side::Right),
    ("above", Side::Above),
    ("below", Side::Below),
];

/// What a paired device may do here. All of it, until the user forbids it that device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Right {
    /// See the screen.
    See,
    /// Use the mouse and keyboard, and change things from the panel.
    Control,
    Clipboard,
    Panel,
}

const RIGHTS: [(&str, Right); 4] = [
    ("see", Right::See),
    ("control", Right::Control),
    ("clipboard", Right::Clipboard),
    ("panel", Right::Panel),
];

fn word<T: PartialEq>(all: &[(&'static str, T)], one: &T) -> String {
    let known = all.iter().find(|(_, other)| other == one);
    known.map_or(String::new(), |(word, _)| (*word).into())
}

fn meaning<T: Copy>(all: &[(&'static str, T)], word: &str) -> Option<T> {
    all.iter().find(|(w, _)| *w == word).map(|(_, one)| *one)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub purpose: Purpose,
    /// Share the mouse again whenever the device is there with which it was shared last.
    pub mouse_by_itself: bool,
    /// The id of that device.
    pub mouse_with: BTreeSet<String>,
    pub view_mbps: Option<u16>,
    pub view_fps: Option<u16>,
    pub av1: bool,
    pub hdr: bool,
    pub sharp_colors: bool,
    pub microphone: bool,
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
    /// The shared mouse leaves this device only after a push against the edge.
    pub share_mouse_push: bool,
    /// The shared mouse stays in a game that fills the screen.
    pub share_mouse_games: bool,
    /// Files that are dragged against the edge can go along with the shared mouse.
    pub share_mouse_files: bool,
    /// Gamepads go along with the mouse.
    pub share_mouse_pads: bool,
    /// What single devices may not do, although others may.
    pub share_not: BTreeMap<String, Vec<Right>>,
    pub tray: bool,
    /// Let web browsers that have paired view this device.
    pub browsers: bool,
    /// Where each paired device was last found, for networks where discovery cannot reach.
    pub addresses: BTreeMap<String, Vec<SocketAddr>>,
    /// What the user calls a device. Tailscale and the other side know only its own name.
    pub names: BTreeMap<String, String>,
    /// When each paired device was last there, in seconds since 1970.
    pub seen: BTreeMap<String, u64>,
    pub kinds: BTreeMap<String, Kind>,
    pub sides: BTreeMap<String, Side>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            purpose: Purpose::default(),
            mouse_by_itself: true,
            mouse_with: BTreeSet::new(),
            view_mbps: None,
            view_fps: None,
            av1: false,
            hdr: false,
            sharp_colors: false,
            microphone: false,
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
            share_mouse_push: true,
            share_mouse_games: true,
            share_mouse_files: true,
            share_mouse_pads: true,
            share_not: BTreeMap::new(),
            tray: true,
            browsers: false,
            addresses: BTreeMap::new(),
            names: BTreeMap::new(),
            seen: BTreeMap::new(),
            kinds: BTreeMap::new(),
            sides: BTreeMap::new(),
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
        let text = self.to_text();
        net::store::replace(
            &folder.join("settings.tmp"),
            &folder.join(FILE),
            text.as_bytes(),
        )
    }

    fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let (name, value) = (name.trim(), value.trim());
            match name {
                "purpose" => all.purpose = meaning(&PURPOSES, value).unwrap_or_default(),
                "mouse_by_itself" => read(value, &mut all.mouse_by_itself),
                "mouse_with" => {
                    all.mouse_with = value.split_whitespace().map(Into::into).collect();
                }
                "view_mbps" => read_limit(value, &mut all.view_mbps),
                "view_fps" => read_limit(value, &mut all.view_fps),
                "av1" => read(value, &mut all.av1),
                "hdr" => read(value, &mut all.hdr),
                "sharp_colors" => read(value, &mut all.sharp_colors),
                "microphone" => read(value, &mut all.microphone),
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
                "share_mouse_push" => read(value, &mut all.share_mouse_push),
                "share_mouse_games" => read(value, &mut all.share_mouse_games),
                "share_mouse_files" => read(value, &mut all.share_mouse_files),
                "share_mouse_pads" => read(value, &mut all.share_mouse_pads),
                "tray" => read(value, &mut all.tray),
                "browsers" => read(value, &mut all.browsers),
                _ => {
                    if let Some(id) = name.strip_prefix(ADDRESS) {
                        let addresses = value.split(',').filter_map(|a| a.parse().ok()).collect();
                        all.addresses.insert(id.into(), addresses);
                    } else if let Some(id) = name.strip_prefix(NOT) {
                        // A word from a newer version forbids something that does not exist here.
                        let not: Vec<_> = value
                            .split(',')
                            .filter_map(|word| meaning(&RIGHTS, word))
                            .collect();
                        if !not.is_empty() {
                            all.share_not.insert(id.into(), not);
                        }
                    } else if let Some(id) = name.strip_prefix(NAME) {
                        all.names.insert(id.into(), value.into());
                    } else if let Some(id) = name.strip_prefix(SEEN) {
                        all.seen.extend(value.parse().map(|at| (id.into(), at)));
                    } else if let Some(id) = name.strip_prefix(SIDE) {
                        all.sides
                            .extend(meaning(&SIDES, value).map(|side| (id.into(), side)));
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
        let with: Vec<_> = self.mouse_with.iter().map(String::as_str).collect();
        let mut text = String::new();
        for (key, value) in [
            ("purpose", word(&PURPOSES, &self.purpose)),
            ("mouse_by_itself", on(self.mouse_by_itself)),
            ("mouse_with", with.join(" ")),
            ("view_mbps", limit(self.view_mbps)),
            ("view_fps", limit(self.view_fps)),
            ("av1", on(self.av1)),
            ("hdr", on(self.hdr)),
            ("sharp_colors", on(self.sharp_colors)),
            ("microphone", on(self.microphone)),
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
            ("share_mouse_push", on(self.share_mouse_push)),
            ("share_mouse_games", on(self.share_mouse_games)),
            ("share_mouse_files", on(self.share_mouse_files)),
            ("share_mouse_pads", on(self.share_mouse_pads)),
            ("tray", on(self.tray)),
            ("browsers", on(self.browsers)),
        ] {
            text += &format!("{key} = {value}\n");
        }
        for (id, not) in &self.share_not {
            let not: Vec<String> = not.iter().map(|right| word(&RIGHTS, right)).collect();
            text += &format!("{NOT}{id} = {}\n", not.join(","));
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
        for (id, side) in &self.sides {
            text += &format!("{SIDE}{id} = {}\n", word(&SIDES, side));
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

    /// Whether a paired device may do this: if all may, and it is not forbidden to this one.
    pub fn allows(&self, id: DeviceId, right: Right) -> bool {
        let everyone = match right {
            Right::See => self.share,
            Right::Control => !self.share_view_only,
            Right::Clipboard => self.share_clipboard,
            Right::Panel => self.share_panel,
        };
        everyone && !self.forbids(id, right)
    }

    /// Whether this is forbidden to this device, whatever others may.
    pub fn forbids(&self, id: DeviceId, right: Right) -> bool {
        let not = self.share_not.get(&id.to_string());
        not.is_some_and(|not| not.contains(&right))
    }

    /// Allows or forbids something to one device.
    pub fn set_right(&mut self, id: DeviceId, right: Right, on: bool) {
        let id = id.to_string();
        let not = self.share_not.entry(id.clone()).or_default();
        not.retain(|other| *other != right);
        if !on {
            not.push(right);
        }
        if not.is_empty() {
            self.share_not.remove(&id);
        }
    }

    /// Whether a device that is here now must go, because it may do less than when it came.
    pub fn takes_from(&self, old: &Self, id: DeviceId) -> bool {
        RIGHTS
            .iter()
            .any(|&(_, right)| old.allows(id, right) && !self.allows(id, right))
    }

    /// What concerns the shared mouse on this device.
    pub fn mouse_options(&self) -> mouse::Options {
        mouse::Options {
            push: self.share_mouse_push,
            stay_in_games: self.share_mouse_games,
            files: self.share_mouse_files,
            pads: self.share_mouse_pads,
        }
    }

    /// Where this device stands, seen from the other one.
    pub fn side(&self, id: DeviceId) -> Side {
        let side = self.sides.get(&id.to_string()).copied();
        side.unwrap_or(Side::Right)
    }

    /// Finds a place for a device whose own one is taken by one of `others`. `None` if there is
    /// one at every side already.
    pub fn free_side(&self, id: DeviceId, others: &[DeviceId]) -> Option<Side> {
        let taken: Vec<_> = others
            .iter()
            .filter(|&&other| other != id)
            .map(|&other| self.side(other))
            .collect();
        let all = [Side::Left, Side::Right, Side::Below, Side::Above];
        let mut wanted = std::iter::once(self.side(id)).chain(all);
        wanted.find(|side| !taken.contains(side))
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
        self.sides.remove(&id);
        self.share_not.remove(&id);
        self.mouse_with.remove(&id);
    }

    /// Takes over what is known about devices, which changes while a page shows older settings.
    pub fn keep_devices_of(&mut self, other: &Self) {
        self.addresses = other.addresses.clone();
        self.names = other.names.clone();
        self.seen = other.seen.clone();
        self.kinds = other.kinds.clone();
        self.sides = other.sides.clone();
        self.mouse_with = other.mouse_with.clone();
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

    /// Without what belongs to a single device: its name has the device's key in it.
    pub fn for_report(&self) -> String {
        self.lines(|line| {
            let name = line.split('=').next().unwrap_or_default();
            !name.contains('.')
        })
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
            (self.hdr, "--hdr"),
            (self.sharp_colors, "--sharp-colors"),
            (self.microphone, "--microphone"),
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
    fn a_new_neighbour_gets_a_free_side() {
        let id = |digit: &str| digit.repeat(64).parse::<DeviceId>().unwrap();
        let mut all = Settings::default();
        let mut others = Vec::new();
        for (digit, side) in [
            ("a", Side::Right),
            ("b", Side::Left),
            ("c", Side::Below),
            ("d", Side::Above),
        ] {
            assert_eq!(all.free_side(id(digit), &others), Some(side));
            all.sides.insert(id(digit).to_string(), side);
            others.push(id(digit));
        }
        assert_eq!(all.free_side(id("e"), &others), None);
        assert_eq!(all.free_side(id("b"), &others), Some(Side::Left));
    }

    #[test]
    fn settings_survive_saving() {
        let mut settings = Settings {
            purpose: Purpose::Mouse,
            mouse_by_itself: false,
            mouse_with: ["ab".into(), "cd".into()].into(),
            view_mbps: Some(60),
            view_fps: Some(120),
            av1: true,
            hdr: true,
            sharp_colors: true,
            microphone: true,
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
            share_mouse_push: false,
            share_mouse_games: false,
            share_mouse_files: false,
            share_mouse_pads: false,
            share_not: [("ab".into(), vec![Right::Control, Right::Panel])].into(),
            tray: false,
            browsers: true,
            addresses: BTreeMap::new(),
            names: [("ab".into(), "My = PC é".into())].into(),
            seen: [("ab".into(), 1_798_000_000)].into(),
            kinds: [("ab".into(), Kind::Laptop)].into(),
            sides: [("ab".into(), Side::Above)].into(),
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
    fn a_report_names_no_device() {
        let id: DeviceId = "ab".repeat(32).parse().unwrap();
        let mut settings = Settings::default();
        settings.set_right(id, Right::See, false);
        settings.seen.insert(id.to_string(), 1);
        settings.addresses.insert(id.to_string(), vec![]);
        assert!(settings.to_text().contains("abab"));
        assert!(!settings.for_report().contains("abab"));
        assert!(settings.for_report().contains("purpose"));
    }

    #[test]
    fn a_right_counts_if_everyone_has_it_and_the_device_keeps_it() {
        let [tv, laptop] = ["ab", "cd"].map(|id| id.repeat(32).parse().unwrap());
        let mut settings = Settings::default();
        let before = settings.clone();
        settings.set_right(tv, Right::Control, false);
        settings.set_right(tv, Right::Control, false);
        assert!(!settings.allows(tv, Right::Control) && settings.allows(tv, Right::See));
        assert!(settings.allows(laptop, Right::Control));
        assert!(settings.takes_from(&before, tv) && !settings.takes_from(&before, laptop));
        assert!(!before.takes_from(&settings, tv));
        // The part that runs before sign-in learns of it, and forgets it again.
        let mut agent = Settings::default();
        agent.share_like(&settings.share_text());
        assert!(!agent.allows(tv, Right::Control));
        settings.set_right(tv, Right::Control, true);
        assert_eq!(settings, before);
        agent.share_like(&settings.share_text());
        assert!(agent.allows(tv, Right::Control));
        settings.share_view_only = true;
        assert!(!settings.allows(laptop, Right::Control));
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
