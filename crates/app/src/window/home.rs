//! The first page: the other device in the middle, and what to do with it below. The landscape
//! around it says how that device is, and stays there while another page is open.

use super::{App, Page, centered, note, row, switch};
use crate::backend::unix_time;
use crate::backend::why::Why;
use crate::mice::Shared;
use crate::scene::{self, Desk, Link, Sky};
use crate::settings::{Purpose, Right, Settings};
use crate::system;
use crate::tailscale::Route;
use crate::theme::{self, Icon, heading, main_button, palette, strong, title};
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, RichText, Sense,
    Spinner, Stroke, TextEdit, Ui, UiBuilder, vec2,
};
use mouse::Side;
use net::discovery::{Kind, Version};
use net::{Device, DeviceId};

const CONTROLS: f32 = 330.0;
/// Below the menu.
pub(super) const TOP: f32 = 76.0;
const DOCK_RADIUS: u8 = 28;

/// What the page shows, copied so that nothing stays locked while it is drawn.
pub(super) struct Now {
    pub settings: Settings,
    pub devices: Vec<Device>,
    online: Vec<DeviceId>,
    /// Online, but only in Tailscale.
    away: Vec<DeviceId>,
    viewing: Option<Viewing>,
    /// Those that share the mouse with this device.
    mice: Vec<Shared>,
    wakeable: Vec<DeviceId>,
    waking: Option<DeviceId>,
    route: Option<Route>,
    pub viewers: Vec<Device>,
    twins: Option<(DeviceId, DeviceId)>,
    /// A paired device with a newer version, by its name.
    newer: Option<(String, Version)>,
}

struct Viewing {
    id: DeviceId,
    second_monitor: bool,
    connected: bool,
    paused: bool,
    status: String,
}

impl Now {
    fn is_online(&self, id: DeviceId) -> bool {
        self.online.contains(&id) || self.shares_mouse(id)
    }

    fn shares_mouse(&self, id: DeviceId) -> bool {
        self.mouse(id).is_some_and(|m| m.connected)
    }

    fn mouse(&self, id: DeviceId) -> Option<&Shared> {
        self.mice.iter().find(|m| m.id == id)
    }

    /// What a device can be used for: a phone has no second monitor, and a TV only takes the mouse.
    fn purposes(&self, id: DeviceId) -> &'static [Purpose] {
        match self.settings.kinds.get(&id.to_string()) {
            Some(Kind::Phone) => &[Purpose::Mouse, Purpose::Control],
            Some(Kind::Tv) => &[Purpose::Mouse],
            _ => &[Purpose::Mouse, Purpose::SecondMonitor, Purpose::Control],
        }
    }

    /// What the user has chosen, if the device can do that.
    fn purpose(&self, id: DeviceId) -> Purpose {
        let can = self.purposes(id);
        let chosen = self.settings.purpose;
        if can.contains(&chosen) {
            chosen
        } else {
            *can.last().unwrap_or(&chosen)
        }
    }

    /// Phones that only control others are seldom seen themselves.
    fn is_viewable(&self, id: DeviceId) -> bool {
        self.is_online(id) || self.settings.is_viewable(id)
    }

    fn can_wake(&self, id: DeviceId) -> bool {
        !self.is_online(id) && self.viewing.is_none() && self.wakeable.contains(&id)
    }

    fn is_viewer(&self, id: DeviceId) -> bool {
        self.viewers.iter().any(|d| d.id == id)
    }

    pub fn device(&self, id: DeviceId) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    fn last_seen(&self, id: DeviceId) -> Option<String> {
        let at = self.settings.seen.get(&id.to_string())?;
        Some(ago(unix_time().saturating_sub(*at)))
    }

    /// The few words that fit below a device's name on Home.
    fn short(&self, device: &Device) -> String {
        let id = device.id;
        if self.is_viewer(id) || self.shares_mouse(id) {
            "Connected now".into()
        } else if self.is_online(id) {
            "Online".into()
        } else {
            let seen = self.last_seen(id);
            seen.map_or("Not seen yet".into(), |seen| format!("Seen {seen}"))
        }
    }

    fn icon(&self, id: DeviceId) -> Icon {
        match self.settings.kinds.get(&id.to_string()) {
            Some(Kind::Laptop) => Icon::Laptop,
            Some(Kind::Desktop | Kind::Tv) => Icon::Desktop,
            Some(Kind::Phone) => Icon::Phone,
            None if self.is_viewable(id) => Icon::Desktop,
            None => Icon::Phone,
        }
    }

    /// What the landscape and the pages are about: the device in use, the one that the user
    /// chose, or else one that is there.
    fn chosen(&self, shown: Option<DeviceId>) -> Option<&Device> {
        let used = self.viewing.as_ref().map(|v| v.id);
        let used = used.or(self.waking).or(shown);
        let used = used.or(self.mice.first().map(|m| m.id));
        let mut viewable = self.devices.iter().filter(|d| self.is_viewable(d.id));
        viewable
            .clone()
            .find(|d| Some(d.id) == used)
            .or_else(|| viewable.clone().find(|d| self.is_online(d.id)))
            .or_else(|| viewable.next())
    }

    pub fn sky(&self, device: Option<&Device>) -> Sky {
        let runs = self
            .viewing
            .as_ref()
            .is_some_and(|v| v.connected && !v.paused)
            || self.mice.iter().any(|m| m.connected && !m.paused);
        match device {
            _ if runs => Sky::Day,
            // Before the first pairing, the picture invites instead of reporting.
            Some(device) if !self.is_online(device.id) && self.viewing.is_none() => Sky::Night,
            _ => Sky::Dusk,
        }
    }

    /// The line below a device's name in the list.
    fn words(&self, device: &Device, this: &str) -> String {
        let id = device.id;
        let seen = self.last_seen(id);
        let is_viewer = self.is_viewer(id);
        let mut words = if is_viewer {
            "Connected now".to_string()
        } else if !self.is_viewable(id) {
            match seen {
                Some(seen) => format!("Can control {this}, last here {seen}"),
                None => format!("Can control {this}"),
            }
        } else if self.is_online(id) {
            "Online".into()
        } else {
            seen.map_or("Not seen yet".into(), |seen| format!("Last seen {seen}"))
        };
        let name = self.settings.name(device);
        let same = |d: &&Device| self.settings.name(d) == name;
        if self.devices.iter().filter(same).count() > 1 {
            // Something must tell them apart.
            words += &format!(" ({})", &id.to_string()[..4]);
        }
        words
    }
}

fn ago(seconds: u64) -> String {
    let some = |number: u64, unit: &str| match number {
        1 => format!("1 {unit} ago"),
        _ => format!("{number} {unit}s ago"),
    };
    match seconds {
        0..60 => "just now".into(),
        60..3600 => some(seconds / 60, "minute"),
        3600..86_400 => some(seconds / 3600, "hour"),
        _ => some(seconds / 86_400, "day"),
    }
}

/// A button that does not compete with the others.
fn quiet_button(ui: &mut Ui, text: &str) -> bool {
    ui.spacing_mut().button_padding.x = 10.0;
    let words = RichText::new(text).color(palette(ui).quiet);
    let response = ui.add(Button::new(words).frame_when_inactive(false));
    response.clicked()
}

impl App {
    pub(super) fn now(&self) -> Now {
        let settings = self.backend.settings();
        let state = self.backend.state();
        let mut online: Vec<_> = state.found.iter().map(|f| f.device.id).collect();
        online.extend(&state.away.awake);
        let reached = state.devices.iter().filter(|d| !online.contains(&d.id));
        let away: Vec<_> = reached
            .filter(|d| state.on_tailscale(d, &settings).is_some())
            .map(|d| d.id)
            .collect();
        online.extend(&away);
        let paired = |id| state.devices.iter().find(|d| d.id == id);
        let newer = state.found.iter().find_map(|found| {
            let version = found.version.filter(|version| version.is_newer())?;
            Some((settings.name(paired(found.device.id)?), version))
        });
        Now {
            newer,
            devices: state.devices.clone(),
            online,
            away,
            viewing: state.viewing.as_ref().map(|v| Viewing {
                id: v.id,
                second_monitor: v.second_monitor,
                connected: v.connected,
                paused: v.paused,
                status: v.status.clone(),
            }),
            mice: match state.mice.is_empty() {
                true => state.mouse_at_agent.iter().cloned().collect(),
                false => state.mice.clone(),
            },
            wakeable: state.away.wakeable.clone(),
            waking: state.away.waking.map(|(id, _)| id),
            route: state.route(),
            viewers: state.viewers.clone(),
            twins: state.twins,
            settings,
        }
    }

    pub(super) fn chosen<'a>(&self, now: &'a Now) -> Option<&'a Device> {
        now.chosen(self.shown)
    }

    pub(super) fn home(&mut self, ui: &mut Ui, now: &Now, space: Rect, words: Color32) {
        let device = self.chosen(now);
        // The dock stands on the lower edge. How high it is, only the previous frame can tell.
        let id = ui.id().with("dock");
        let known: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(150.0);
        let dock = space.with_min_y(space.bottom() - known);
        let corners = CornerRadius {
            nw: DOCK_RADIUS,
            ne: DOCK_RADIUS,
            ..CornerRadius::ZERO
        };
        let above = space.with_min_y(space.top() + TOP).with_max_y(dock.top());
        self.device_above(ui, now, device, above, words, 34.0);

        ui.painter().rect_filled(dock, corners, palette(ui).ground);
        let inside = dock.shrink2(vec2(24.0, 0.0));
        let used = ui
            .scope_builder(UiBuilder::new().max_rect(inside), |ui| {
                ui.add_space(14.0);
                self.message(ui);
                self.news(ui, now);
                match device {
                    Some(device) => {
                        centered(ui, "actions", |ui| {
                            self.purposes(ui, now, device.id);
                            self.actions(ui, now, device);
                        });
                        ui.add_space(4.0);
                        ui.separator();
                        self.devices(ui, now, device.id);
                    }
                    None => {
                        let first =
                            centered(ui, "first", |ui| main_button(ui, "Pair a device").clicked());
                        if first {
                            self.open(Page::Pair);
                        }
                    }
                }
                ui.add_space(10.0);
                ui.min_rect().height()
            })
            .inner;
        if (used - known).abs() > 0.5 {
            ui.data_mut(|data| data.insert_temp(id, used));
            ui.ctx().request_discard("the dock has another height");
        }
    }

    /// The same device beside an open page, with its main button.
    pub(super) fn aside(&mut self, ui: &mut Ui, now: &Now, space: Rect, words: Color32) {
        let device = self.chosen(now);
        let at = |part: f32| space.top() + space.height() * part;
        let above = space.with_min_y(at(0.24)).with_max_y(at(0.74));
        self.device_above(ui, now, device, above, words, 26.0);
        let Some(device) = device else {
            return;
        };
        let below = space.with_min_y(at(0.74) + 24.0);
        ui.scope_builder(UiBuilder::new().max_rect(below), |ui| {
            // On the hills, quiet buttons need the color of the ground.
            let ground = palette(ui).ground;
            ui.visuals_mut().widgets.inactive.weak_bg_fill = ground;
            centered(ui, "aside", |ui| self.actions(ui, now, device));
        });
    }

    /// The name, how it is going, and the two screens.
    fn device_above(
        &mut self,
        ui: &mut Ui,
        now: &Now,
        device: Option<&Device>,
        space: Rect,
        words: Color32,
        size: f32,
    ) {
        let inside = space.shrink2(vec2(20.0, 0.0));
        let used = ui
            .scope_builder(UiBuilder::new().max_rect(inside), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.spacing_mut().interact_size.y = 32.0;
                let name = device.map(|d| now.settings.name(d));
                ui.vertical_centered(|ui| {
                    let line = |name: String| egui::Label::new(title(name).size(size).color(words));
                    // Only the name of a device can be too long for any room.
                    match name {
                        Some(name) => ui.add(line(name).truncate()),
                        None => ui.add(line("Bring in your other device".into()).wrap()),
                    };
                });
                let status = device.map(|device| self.status(now, device));
                let (status, explain) = status.unwrap_or((
                    "Open Tether there as well. Then pair the two with a six-digit code.".into(),
                    false,
                ));
                let mut asked = false;
                let mut why = |ui: &mut Ui| {
                    ui.spacing_mut().button_padding = vec2(6.0, 4.0);
                    let why = RichText::new("Why?").color(words).underline();
                    asked = ui.add(Button::new(why).frame(false)).clicked();
                };
                let status = RichText::new(status).color(words);
                if explain && ui.available_width() > 450.0 {
                    centered(ui, "status", |ui| {
                        ui.label(status);
                        why(ui);
                    });
                } else {
                    ui.vertical_centered(|ui| {
                        ui.label(status);
                        if explain {
                            why(ui);
                        }
                    });
                }
                if asked && let Some(device) = device {
                    self.backend.ask_why(device, self.kind_word());
                    self.open(Page::Why);
                }
                ui.min_rect().height()
            })
            .inner;
        let gap = 12.0;
        let screens = inside
            .with_min_y(space.top() + used + gap)
            .with_max_y(space.bottom() - 22.0);
        if screens.height() < 60.0 {
            return;
        }
        // Larger than this, the two look lost.
        let screens = screens.with_min_y(screens.top().max(screens.bottom() - 270.0));
        self.desk(ui, now, device, screens);
    }

    fn desk(&mut self, ui: &mut Ui, now: &Now, device: Option<&Device>, space: Rect) {
        let connected = now.viewing.as_ref().filter(|v| v.connected);
        let paused = connected.is_some_and(|v| v.paused);
        let mouse = device.and_then(|d| now.mouse(d.id));
        let mouse = mouse.filter(|m| m.connected && !m.paused);
        let name = if self.is_laptop {
            "This laptop"
        } else {
            "This PC"
        };
        let desk = Desk {
            link: match connected {
                Some(v) if v.paused => Link::None,
                None => Link::None,
                Some(v) if v.second_monitor => Link::Extended,
                Some(_) => Link::Mirrored,
            },
            online: device.is_none_or(|d| now.is_online(d.id)) || connected.is_some(),
            laptop: self.is_laptop,
            side: device.map_or(Side::Right, |d| now.settings.side(d.id)),
            mouse: mouse.map(|m| m.there.unwrap_or(false)),
            words: if paused { "Paused" } else { name },
            name,
            animate: system::wants_animations(),
        };
        let moved = scene::show(ui, space, palette(ui), &desk);
        if let (Some(side), Some(device)) = (moved, device) {
            self.backend.place(device.id, side);
        }
    }

    /// How it is going with a device, and whether the user may ask why.
    fn status(&self, now: &Now, device: &Device) -> (String, bool) {
        let id = device.id;
        let over = match now.route {
            Some(Route::Direct) => ", direct over Tailscale",
            Some(Route::Relayed) => ", relayed by Tailscale, which adds much delay",
            None => "",
        };
        let with = |words: &str, numbers: &str| match numbers {
            "" => words.to_string(),
            _ => format!("{words}, {numbers}{over}"),
        };
        let mouse = now.mouse(id);
        let elsewhere = now.mice.iter().find(|m| m.there == Some(true));
        let elsewhere = elsewhere.and_then(|m| now.device(m.id));
        let words = match &now.viewing {
            Some(v) if v.paused => "Paused. The mouse and keyboard stay here.".into(),
            Some(v) if v.connected && v.second_monitor => with("One desktop", &v.status),
            Some(v) if v.connected => with("Connected", &v.status),
            Some(v) => v.status.clone(),
            None if now.waking == Some(id) => "Waking. This can take a minute.".into(),
            None => match mouse {
                Some(m) if m.paused => "Paused. Each device has its own mouse.".into(),
                Some(m) if m.connected => match m.there {
                    None => {
                        let side = match now.settings.side(id).opposite() {
                            Side::Left => "left",
                            Side::Right => "right",
                            Side::Above => "upper",
                            Side::Below => "lower",
                        };
                        format!("Connected. Push the mouse over the {side} edge to cross.")
                    }
                    Some(true) => {
                        format!("Mouse and keyboard are on {}", now.settings.name(device))
                    }
                    Some(false) => {
                        let place = elsewhere.map(|there| now.settings.name(there));
                        let place = place.unwrap_or(self.this().into());
                        format!("Mouse and keyboard are on {place}")
                    }
                },
                Some(m) => m.status.into(),
                // Only discovery tells whether a device is there. Without it, trying is all we
                // can do.
                None if now.away.contains(&id) => "Online in Tailscale".into(),
                None if now.is_online(id) => "Online".into(),
                None => {
                    let seen = now.last_seen(id);
                    let seen = seen.map_or(String::new(), |seen| format!(" Last seen {seen}."));
                    return (format!("Off, or on another network.{seen}"), true);
                }
            },
        };
        (words, false)
    }

    /// What to use the device for. That stays as it is while it is in use.
    fn purposes(&mut self, ui: &mut Ui, now: &Now, id: DeviceId) {
        let current = match &now.viewing {
            Some(v) if v.second_monitor => Purpose::SecondMonitor,
            Some(_) => Purpose::Control,
            None => now.purpose(id),
        };
        let free = now.viewing.is_none() && now.waking.is_none();
        let colors = palette(ui);
        let mut chosen = None;
        Frame::new()
            .fill(colors.soft)
            .corner_radius(26)
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_enabled_ui(free, |ui| {
                    let all = [
                        (Purpose::Mouse, Icon::Mouse, "Share mouse"),
                        (Purpose::SecondMonitor, Icon::AddScreen, "Second monitor"),
                        (Purpose::Control, Icon::Control, "Control"),
                    ];
                    let can = now.purposes(id);
                    for (purpose, icon, name) in all.into_iter().filter(|(p, ..)| can.contains(p)) {
                        let on = purpose == current;
                        let fill = colors.ground;
                        if theme::segment(ui, Some(icon), name, on, fill).clicked() && !on {
                            chosen = Some(purpose);
                        }
                    }
                });
            });
        if let Some(purpose) = chosen {
            // Another purpose ends the shared mouse only once it is started.
            self.backend.choose(purpose);
        }
    }

    /// The main button is whatever helps now.
    fn actions(&mut self, ui: &mut Ui, now: &Now, device: &Device) {
        ui.spacing_mut().interact_size.y = 52.0;
        let round = CornerRadius::same(26);
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.corner_radius = round;
        widgets.hovered.corner_radius = round;
        widgets.active.corner_radius = round;
        let id = device.id;
        if let Some(viewing) = &now.viewing {
            if !viewing.connected {
                if main_button(ui, "Cancel").clicked() {
                    self.backend.stop_viewing();
                }
                return;
            }
            let words = if viewing.paused { "Resume" } else { "Pause" };
            if main_button(ui, words).clicked() {
                self.backend.pause_viewing(!viewing.paused);
            }
            if ui.button("Stop").clicked() {
                self.backend.stop_viewing();
            }
            return;
        }
        if now.waking.is_some() {
            if main_button(ui, "Cancel").clicked() {
                self.backend.stop_waking();
            }
            return;
        }
        let purpose = now.purpose(id);
        if let Some(mouse) = now.mouse(id).filter(|_| purpose == Purpose::Mouse) {
            if mouse.connected {
                let words = if mouse.paused { "Resume" } else { "Pause" };
                if main_button(ui, words).clicked() {
                    self.backend.pause_mouse(!mouse.paused);
                }
                if ui.button("Stop").clicked() {
                    self.backend.stop_mouse(id);
                }
            } else if main_button(ui, "Cancel").clicked() {
                self.backend.stop_mouse(id);
            }
            return;
        }
        // The mouse is shared, but the user looks for something else.
        if now.mouse(id).is_some() && ui.button("Stop sharing").clicked() {
            self.backend.stop_mouse(id);
        }
        let wake = now.can_wake(id);
        if wake && main_button(ui, "Wake").clicked() {
            self.backend.wake(device);
        }
        let start = if wake {
            ui.button("Start")
        } else {
            main_button(ui, "Start")
        };
        if start.clicked() {
            self.backend.state().why = None;
            match purpose {
                Purpose::Mouse => self.backend.start_mouse(id),
                Purpose::SecondMonitor => self.backend.view(id, true),
                Purpose::Control => self.backend.view(id, false),
            }
        }
    }

    /// All paired devices, in as many rows as they need.
    fn devices(&mut self, ui: &mut Ui, now: &Now, shown: DeviceId) {
        const PAIR: &str = "Pair a device";
        let dismiss = "Disconnect";
        let gap = 4.0;
        let room = ui.available_width();
        let mut rows: Vec<(f32, Vec<Option<&Device>>)> = vec![(0.0, vec![])];
        let all = now.devices.iter().map(Some).chain([None]);
        for device in all {
            let width = match device {
                Some(device) => {
                    let name = now.settings.name(device);
                    let more = if now.is_viewer(device.id) { 120.0 } else { 0.0 };
                    theme::chip_width(ui, &name, &now.short(device)) + more
                }
                None => theme::chip_width(ui, PAIR, ""),
            };
            if let Some((used, row)) = rows.last_mut()
                && (row.is_empty() || *used + gap + width <= room)
            {
                *used += gap + width;
                row.push(device);
                continue;
            }
            rows.push((width, vec![device]));
        }
        let busy = now.viewing.is_some() || now.waking.is_some();
        for (index, (_, row)) in rows.iter().enumerate() {
            centered(ui, &format!("devices {index}"), |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for device in row {
                    let Some(device) = device else {
                        if theme::chip(ui, Icon::Plus, PAIR, "", false).clicked() {
                            self.open(Page::Pair);
                        }
                        continue;
                    };
                    let id = device.id;
                    let name = now.settings.name(device);
                    let words = now.short(device);
                    let chip = theme::chip(ui, now.icon(id), &name, &words, id == shown);
                    if chip.clicked() {
                        if !now.is_viewable(id) {
                            self.open(Page::ThisDevice);
                        } else if !busy {
                            self.shown = Some(id);
                        }
                    }
                    let is_viewer = now.is_viewer(id);
                    if is_viewer && ui.button(dismiss).clicked() {
                        self.backend.dismiss(id);
                    }
                }
            });
        }
    }

    /// What the user should decide, above everything else.
    fn news(&mut self, ui: &mut Ui, now: &Now) {
        if self.backend.was_shut_out() {
            let name = format!("Locked, so {} could not be used from afar", self.this());
            let words = "Let paired devices unlock it too? Windows asks you first.";
            row(ui, &name, words, |ui| {
                if ui.button("Turn on").clicked() {
                    self.backend.forget_shut_out();
                    if self.backend.state().reach.installed_copy {
                        self.backend.turn_reach_on();
                    } else {
                        self.open(Page::ThisDevice);
                    }
                }
                if ui.button("Not now").clicked() {
                    self.backend.forget_shut_out();
                }
            });
        }
        if let Some((name, version)) = &now.newer
            && !self.knows_of_newer
        {
            let own = env!("CARGO_PKG_VERSION");
            let title = format!("{name} has a newer Tether");
            let words = format!("It has {version}, and this {} has {own}.", self.kind_word());
            row(ui, &title, &words, |ui| {
                self.knows_of_newer |= ui.button("OK").clicked();
            });
        }
        if let Some((new, old)) = now.twins
            && let Some(device) = now.device(new)
        {
            let words = "An older entry has the same name. Replace it?";
            row(ui, &device.name, words, |ui| {
                if ui.button("Replace").clicked() {
                    self.backend.replace(new, old);
                }
                if ui.button("Keep both").clicked() {
                    self.backend.state().twins = None;
                }
            });
        }
    }

    fn kind_word(&self) -> &'static str {
        if self.is_laptop { "laptop" } else { "PC" }
    }

    /// The answer to "Why?".
    pub(super) fn why(&mut self, ui: &mut Ui, now: &Now) {
        let mut close = false;
        {
            let state = self.backend.state();
            let Some(Why { id, found }) = state.why.as_ref() else {
                drop(state);
                return self.open(Page::Home);
            };
            let name = now.device(*id).map(|d| now.settings.name(d));
            let name = name.unwrap_or("this device".into());
            ui.add_space(12.0);
            ui.label(heading(format!("Why can I not reach {name}?")));
            ui.add_space(8.0);
            match found {
                None => {
                    ui.horizontal(|ui| {
                        ui.add(Spinner::new().size(18.0));
                        note(ui, "Checking the network, Tether and Tailscale");
                    });
                }
                Some(found) => {
                    for (good, words) in &found.checks {
                        ui.horizontal(|ui| {
                            mark(ui, *good);
                            ui.add_space(4.0);
                            ui.label(words);
                        });
                        ui.separator();
                    }
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(strong(found.advice.as_str())).wrap());
                    if now.can_wake(*id) {
                        note(
                            ui,
                            "Wake needs a network cable there, and Wake-on-LAN on in its BIOS and \
                             Windows.",
                        );
                    }
                }
            }
            ui.add_space(16.0);
            close |= ui.button("Close").clicked();
        }
        if close {
            self.open(Page::Home);
        }
    }

    pub(super) fn device_row(&mut self, ui: &mut Ui, now: &Now, device: &Device) {
        let id = device.id;
        let name = now.settings.name(device);
        let in_use = now.viewing.as_ref().is_some_and(|v| v.id == id) || now.mouse(id).is_some();
        let removing = self.forgetting == Some(id);
        ui.horizontal(|ui| {
            ui.set_min_height(48.0);
            let (rect, _) = ui.allocate_exact_size(vec2(32.0, 48.0), Sense::hover());
            theme::draw_icon(ui, rect.center(), now.icon(id), palette(ui).text);
            if let Some((_, text)) = self.renaming.as_mut().filter(|(one, _)| *one == id) {
                if let Some(save) = name_field(ui, &device.name, text) {
                    if save {
                        self.backend.rename(device, text);
                    }
                    self.renaming = None;
                }
                return;
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.set_width((ui.available_width() - CONTROLS).max(120.0));
                ui.add_space(5.0);
                ui.add(egui::Label::new(strong(&name)).truncate());
                if removing {
                    note(ui, "Remove it? It then needs a new code to connect.");
                } else {
                    note(ui, now.words(device, self.this()));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if removing {
                    let really = RichText::new("Remove it").color(palette(ui).problem);
                    if ui.button(really).clicked() {
                        self.backend.forget(id);
                        self.forgetting = None;
                    }
                    if ui.button("Keep").clicked() {
                        self.forgetting = None;
                    }
                    return;
                }
                ui.add_enabled_ui(!in_use, |ui| {
                    if quiet_button(ui, "Remove") {
                        self.forgetting = Some(id);
                        self.renaming = None;
                    }
                });
                if quiet_button(ui, "Rename") {
                    self.renaming = Some((id, name.clone()));
                    self.forgetting = None;
                }
                if quiet_button(ui, "Rights") {
                    let is_shown = self.allowing == Some(id);
                    self.allowing = (!is_shown).then_some(id);
                }
            });
        });
        ui.separator();
        if self.allowing == Some(id) {
            self.rights(ui, now, device);
        }
    }

    /// What one device may do here.
    fn rights(&mut self, ui: &mut Ui, now: &Now, device: &Device) {
        let (id, this) = (device.id, self.this());
        let mut settings = now.settings.clone();
        for (right, name, words) in [
            (Right::See, format!("See {this}"), "Its screen, with sound."),
            (
                Right::Control,
                format!("Control {this}"),
                "Mouse, keyboard, gamepads and the buttons of the panel.",
            ),
            (
                Right::Clipboard,
                "Share the clipboard".into(),
                "Copy on one, paste on the other.",
            ),
            (
                Right::Panel,
                "Open the panel".into(),
                "On a phone: load, music, games and more.",
            ),
        ] {
            let mut on = !settings.forbids(id, right);
            // It is off for all of them, so this switch alone would change nothing.
            let words = if on && !settings.allows(id, right) {
                "Off for every device, in the settings."
            } else {
                words
            };
            switch(ui, &name, words, &mut on);
            settings.set_right(id, right, on);
        }
        if settings != now.settings {
            self.backend.change_settings(settings);
        }
    }
}

/// Where the user types another name. Returns whether to save it, once that is decided.
fn name_field(ui: &mut Ui, own_name: &str, text: &mut String) -> Option<bool> {
    let radius = CornerRadius::same(10);
    ui.visuals_mut().widgets.inactive.corner_radius = radius;
    ui.visuals_mut().widgets.hovered.corner_radius = radius;
    let field = TextEdit::singleline(text)
        .id(egui::Id::new("device name"))
        .hint_text(own_name)
        .desired_width(260.0)
        .margin(Margin::symmetric(14, 10));
    let field = ui.add(field);
    field.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Name of the device")
    });
    let left = field.lost_focus();
    if !left && ui.memory(|memory| memory.focused().is_none()) {
        field.request_focus();
    }
    let pressed = |key| left && ui.input(|i| i.key_pressed(key));
    let (mut save, mut cancel) = (pressed(Key::Enter), pressed(Key::Escape));
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        save |= ui.button("Save").clicked();
        cancel |= ui.button("Cancel").clicked();
    });
    (save || cancel).then_some(save)
}

/// A tick or a cross, drawn because the fonts may lack them.
fn mark(ui: &mut Ui, good: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
    let palette = palette(ui);
    let at = |x: f32, y: f32| rect.center() + vec2(x, y);
    let color = if good { palette.good } else { palette.problem };
    let line = Stroke::new(2.0, color);
    let painter = ui.painter();
    if good {
        painter.line_segment([at(-5.0, 0.0), at(-1.0, 4.0)], line);
        painter.line_segment([at(-1.0, 4.0), at(5.0, -4.0)], line);
    } else {
        painter.line_segment([at(-4.0, -4.0), at(4.0, 4.0)], line);
        painter.line_segment([at(-4.0, 4.0), at(4.0, -4.0)], line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    fn device(digit: &str, name: &str) -> Device {
        Device {
            id: digit.repeat(64).parse().unwrap(),
            name: name.into(),
        }
    }

    #[test]
    fn a_name_is_typed_and_saved_with_enter() {
        use egui::{Event, Modifiers};
        let context = egui::Context::default();
        let mut text = "PC".to_string();
        let frame = |events, text: &mut String| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 200.0))),
                events,
                ..Default::default()
            };
            let mut answer = None;
            let _ = context.run_ui(input, |ui| answer = name_field(ui, "PC", text));
            answer
        };
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        // It has the keyboard at once.
        assert_eq!(frame(vec![], &mut text), None);
        assert_eq!(frame(vec![], &mut text), None);
        assert_eq!(frame(vec![Event::Text(" 2".into())], &mut text), None);
        assert_eq!(text, "PC 2");
        assert_eq!(frame(vec![key(Key::Enter)], &mut text), Some(true));
        assert_eq!(frame(vec![], &mut text), None);
        assert_eq!(frame(vec![], &mut text), None);
        assert_eq!(frame(vec![key(Key::Escape)], &mut text), Some(false));
    }

    #[test]
    fn times_read_naturally() {
        for (seconds, words) in [
            (5, "just now"),
            (60, "1 minute ago"),
            (7_300, "2 hours ago"),
            (86_400, "1 day ago"),
            (900_000, "10 days ago"),
        ] {
            assert_eq!(ago(seconds), words);
        }
    }

    #[test]
    fn devices_are_described_by_what_they_can_do() {
        let (pc, phone, old) = (
            device("a", "PC"),
            device("b", "Phone"),
            device("c", "Phone"),
        );
        let mut settings = Settings::default();
        let address = ([192, 0, 2, 1], 5).into();
        settings.addresses.insert(pc.id.to_string(), vec![address]);
        settings
            .seen
            .insert(old.id.to_string(), unix_time() - 7_300);
        let mut now = Now {
            settings,
            devices: vec![pc.clone(), phone.clone(), old.clone()],
            online: vec![],
            away: vec![],
            viewing: None,
            mice: Vec::new(),
            wakeable: vec![],
            waking: None,
            route: None,
            viewers: vec![phone.clone()],
            twins: None,
            newer: None,
        };
        let words = |now: &Now, device| now.words(device, "this laptop");
        assert_eq!(words(&now, &pc), "Not seen yet");
        assert_eq!(words(&now, &phone), "Connected now (bbbb)");
        assert_eq!(
            words(&now, &old),
            "Can control this laptop, last here 2 hours ago (cccc)"
        );
        now.settings.rename(&old, "Old phone");
        assert_eq!(words(&now, &phone), "Connected now");
        now.online.push(pc.id);
        assert_eq!(words(&now, &pc), "Online");
    }
}
