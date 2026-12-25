//! The first page: the other device in the middle, and all paired ones below.

use super::{App, Page, centered, column, note, row};
use crate::backend::unix_time;
use crate::backend::why::Why;
use crate::scene::{self, Desk, Link};
use crate::settings::Settings;
use crate::system;
use crate::tailscale::Route;
use crate::theme::{main_button, palette, strong, title};
use eframe::egui::{
    self, Align, Button, CornerRadius, Key, Layout, Margin, Pos2, Rect, RichText, Spinner, Stroke,
    StrokeKind, TextEdit, Ui, vec2,
};
use net::discovery::Kind;
use net::{Device, DeviceId};

/// The height of a row in the list, with its line.
const ROW: f32 = 70.0;
const CONTROLS: f32 = 300.0;

/// What the page shows, copied so that nothing stays locked while it is drawn.
struct Now {
    settings: Settings,
    devices: Vec<Device>,
    online: Vec<DeviceId>,
    /// Online, but only in Tailscale.
    away: Vec<DeviceId>,
    /// The device, whether as a second monitor, whether connected, and how it is going.
    viewing: Option<(DeviceId, bool, bool, String)>,
    wakeable: Vec<DeviceId>,
    waking: Option<DeviceId>,
    route: Option<Route>,
    viewed_by: Option<Device>,
    twins: Option<(DeviceId, DeviceId)>,
}

impl Now {
    fn is_online(&self, id: DeviceId) -> bool {
        self.online.contains(&id)
    }

    /// Phones and the like only control others, and never show their own screen.
    fn is_viewable(&self, id: DeviceId) -> bool {
        self.is_online(id) || self.settings.is_viewable(id)
    }

    fn can_wake(&self, id: DeviceId) -> bool {
        !self.is_online(id) && self.viewing.is_none() && self.wakeable.contains(&id)
    }

    fn device(&self, id: DeviceId) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    fn last_seen(&self, id: DeviceId) -> Option<String> {
        let at = self.settings.seen.get(&id.to_string())?;
        Some(ago(unix_time().saturating_sub(*at)))
    }

    /// The line below a device's name in the list.
    fn words(&self, device: &Device, this: &str) -> String {
        let id = device.id;
        let seen = self.last_seen(id);
        let is_viewer = self.viewed_by.as_ref().is_some_and(|d| d.id == id);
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

/// `None` stands for a device that only controls others, like a phone.
fn picture(ui: &mut Ui, kind: Option<Kind>) {
    let (rect, _) = ui.allocate_exact_size(vec2(32.0, 48.0), egui::Sense::hover());
    let center = rect.center();
    let color = palette(ui).quiet;
    let line = Stroke::new(1.5, color);
    let painter = ui.painter();
    let screen = |middle: Pos2, size| {
        let rect = Rect::from_center_size(middle, size);
        painter.rect_stroke(rect, 2.5, line, StrokeKind::Middle);
    };
    let bar = |y: f32, half: f32| {
        painter.hline(center.x - half..=center.x + half, center.y + y, line);
    };
    match kind {
        Some(Kind::Laptop) => {
            screen(center - vec2(0.0, 2.0), vec2(18.0, 12.0));
            bar(7.0, 12.0);
        }
        Some(Kind::Desktop) => {
            screen(center - vec2(0.0, 3.0), vec2(22.0, 14.0));
            painter.vline(center.x, center.y + 4.0..=center.y + 8.0, line);
            bar(8.0, 5.0);
        }
        None => {
            screen(center, vec2(12.0, 21.0));
            bar(7.0, 2.0);
        }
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
    fn now(&self) -> Now {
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
        Now {
            devices: state.devices.clone(),
            online,
            away,
            viewing: state
                .viewing
                .as_ref()
                .map(|v| (v.id, v.second_monitor, v.connected, v.status.clone())),
            wakeable: state.away.wakeable.clone(),
            waking: state.away.waking.map(|(id, _)| id),
            route: state.route(),
            viewed_by: state.viewed_by.clone(),
            twins: state.twins,
            settings,
        }
    }

    pub(super) fn home(&mut self, ui: &mut Ui) {
        let now = self.now();
        // The one in use, or the one that the user chose, or else one that is there.
        let used = now.viewing.as_ref().map(|(id, ..)| *id);
        let used = used.or(now.waking).or(self.shown);
        let mut viewable = now.devices.iter().filter(|d| now.is_viewable(d.id));
        let device = viewable
            .clone()
            .find(|d| Some(d.id) == used)
            .or_else(|| viewable.clone().find(|d| now.is_online(d.id)))
            .or_else(|| viewable.next());

        let news =
            f32::from(u8::from(now.viewed_by.is_some())) + f32::from(u8::from(now.twins.is_some()));
        column(ui, |ui| self.news(ui, &now));
        // The rows below keep their place, and the picture takes what is left.
        let rows = now.devices.len().min(3) as f32 + news;
        let hint = if device.is_some_and(|d| now.can_wake(d.id)) {
            24.0
        } else {
            0.0
        };
        let is_explained = {
            let state = self.backend.state();
            let why = state.why.as_ref();
            why.is_some_and(|why| Some(why.id) == device.map(|d| d.id))
        };
        let hint = if is_explained { hint + 190.0 } else { hint };
        let height = (ui.available_height() - 262.0 - hint - rows * ROW).clamp(150.0, 330.0);
        self.desk(ui, &now, device, height);
        ui.add_space(12.0);
        match device {
            Some(device) => self.chosen_device(ui, &now, device),
            None => self.invitation(ui),
        }
        if now.devices.is_empty() {
            return;
        }
        ui.add_space(16.0);
        column(ui, |ui| {
            ui.separator();
            // The one above comes first, so that it can be managed as well.
            let shown = device.map(|d| d.id);
            let (first, others): (Vec<_>, Vec<_>) =
                now.devices.iter().partition(|d| Some(d.id) == shown);
            for device in first.into_iter().chain(others) {
                self.device_row(ui, &now, device, Some(device.id) == shown);
            }
            row(ui, "Another device", "", |ui| {
                if ui.button("Pair a device").clicked() {
                    self.open(Page::Pair);
                }
            });
        });
    }

    /// What the user should know or decide, above everything else.
    fn news(&mut self, ui: &mut Ui, now: &Now) {
        if let Some(viewer) = &now.viewed_by {
            let name = now.device(viewer.id).unwrap_or(viewer);
            let name = now.settings.name(name);
            let words = format!("Connected to {} now.", self.this());
            row(ui, &name, &words, |ui| {
                if ui.button("Disconnect").clicked() {
                    self.backend.dismiss();
                }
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

    fn desk(&self, ui: &mut Ui, now: &Now, device: Option<&Device>, height: f32) {
        let connected = now
            .viewing
            .as_ref()
            .filter(|(_, _, connected, _)| *connected);
        let desk = Desk {
            link: match connected {
                None => Link::None,
                Some((_, true, ..)) => Link::Extended,
                Some((_, false, ..)) => Link::Mirrored,
            },
            // Before the first pairing, the picture invites instead of reporting.
            online: device.is_none_or(|d| now.is_online(d.id)) || connected.is_some(),
            laptop: self.is_laptop,
            words: if self.is_laptop {
                "This laptop"
            } else {
                "This PC"
            },
            animate: system::wants_animations(),
        };
        scene::show(ui, palette(ui), &desk, height);
    }

    fn invitation(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.label(title("Bring in your other device"));
            note(
                ui,
                "Open Tether there as well. Then pair the two with a six-digit code.",
            );
        });
        ui.add_space(12.0);
        if centered(ui, "first", |ui| main_button(ui, "Pair a device").clicked()) {
            self.open(Page::Pair);
        }
    }

    fn chosen_device(&mut self, ui: &mut Ui, now: &Now, device: &Device) {
        let this = self.this();
        let id = device.id;
        let name = &now.settings.name(device);
        // Only discovery tells whether a device is there. Without it, trying is all we can do.
        let here = now.is_online(id);
        let can_wake = now.can_wake(id);
        let over = match now.route {
            Some(Route::Direct) => ", direct over Tailscale",
            Some(Route::Relayed) => ", relayed by Tailscale, which adds much delay",
            None => "",
        };
        let with = |words: &str, numbers: &str| match numbers {
            "" => words.to_string(),
            _ => format!("{words}, {numbers}{over}"),
        };
        let (heading, status) = match &now.viewing {
            Some((_, true, true, numbers)) => {
                (format!("{name} and {this}"), with("One desktop", numbers))
            }
            Some((_, false, true, numbers)) => (name.clone(), with("Connected", numbers)),
            Some((_, _, false, status)) => (name.clone(), status.clone()),
            None if now.waking == Some(id) => {
                (name.clone(), "Waking. This can take a minute.".into())
            }
            None if now.away.contains(&id) => (name.clone(), "Online in Tailscale".into()),
            None if here => (name.clone(), "Online".into()),
            None => (name.clone(), "Off, or on another network".into()),
        };
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(egui::Label::new(title(heading)).truncate());
            let color = palette(ui).quiet;
            ui.label(RichText::new(status).color(color));
        });
        ui.add_space(12.0);
        let mut view = None;
        centered(ui, "actions", |ui| match &now.viewing {
            Some((_, second_monitor, connected, _)) => {
                let words = match (connected, second_monitor) {
                    (false, _) => "Cancel",
                    (true, true) => "Remove second monitor",
                    (true, false) => "Disconnect",
                };
                if main_button(ui, words).clicked() {
                    self.backend.stop_viewing();
                }
            }
            None if now.waking.is_some() => {
                if main_button(ui, "Cancel").clicked() {
                    self.backend.stop_waking();
                }
            }
            None => {
                // The main button is whatever helps now.
                if can_wake && main_button(ui, "Wake").clicked() {
                    self.backend.wake(device);
                }
                let extend = format!("Extend to {this}");
                let extend = if here {
                    main_button(ui, &extend)
                } else {
                    ui.button(extend)
                };
                if extend.clicked() {
                    view = Some(true);
                }
                if ui.button(format!("Control {name}")).clicked() {
                    view = Some(false);
                }
                if !here && ui.button("Why?").clicked() {
                    self.backend.ask_why(device, self.kind_word());
                }
            }
        });
        if can_wake {
            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                note(
                    ui,
                    "Wake needs a network cable there, and Wake-on-LAN on in its BIOS and Windows.",
                );
            });
        }
        if let Some(second_monitor) = view {
            self.backend.state().why = None;
            self.backend.view(id, second_monitor);
        }
        self.reasons(ui, id);
    }

    fn kind_word(&self) -> &'static str {
        if self.is_laptop { "laptop" } else { "PC" }
    }

    /// The answer to "Why?".
    fn reasons(&self, ui: &mut Ui, id: DeviceId) {
        let mut close = false;
        {
            let state = self.backend.state();
            let Some(Why { found, .. }) = state.why.as_ref().filter(|why| why.id == id) else {
                return;
            };
            ui.add_space(12.0);
            column(ui, |ui| {
                let Some(found) = found else {
                    ui.horizontal(|ui| {
                        ui.add(Spinner::new().size(18.0));
                        note(ui, "Checking the network, Tether and Tailscale");
                    });
                    return;
                };
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.scope(|ui| {
                    ui.spacing_mut().interact_size.y = 20.0;
                    for (good, words) in &found.checks {
                        ui.horizontal(|ui| {
                            mark(ui, *good);
                            ui.label(words);
                        });
                    }
                });
                ui.add_space(4.0);
                ui.add(egui::Label::new(strong(found.advice.as_str())).wrap());
                ui.add_space(4.0);
                close = ui.button("Close").clicked();
            });
        }
        if close {
            self.backend.state().why = None;
        }
    }

    fn device_row(&mut self, ui: &mut Ui, now: &Now, device: &Device, is_shown: bool) {
        let id = device.id;
        let name = now.settings.name(device);
        let viewable = now.is_viewable(id);
        let kind = now.settings.kinds.get(&id.to_string()).copied();
        let kind = kind.or(viewable.then_some(Kind::Desktop));
        let in_use = now.viewing.as_ref().is_some_and(|(used, ..)| *used == id);
        let removing = self.forgetting == Some(id);
        ui.horizontal(|ui| {
            ui.set_min_height(48.0);
            picture(ui, kind);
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
                if viewable && !is_shown {
                    let free = now.viewing.is_none() && now.waking.is_none();
                    if ui.add_enabled(free, Button::new("Choose")).clicked() {
                        self.shown = Some(id);
                    }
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
            });
        });
        ui.separator();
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
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 200.0))),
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
            wakeable: vec![],
            waking: None,
            route: None,
            viewed_by: Some(phone.clone()),
            twins: None,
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
