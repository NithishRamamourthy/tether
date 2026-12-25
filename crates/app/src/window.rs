//! The window. It draws what the backend knows, and passes on what the user wants.

mod reach;

use crate::backend::{Backend, Message, Pairing, Target};
use crate::scene::{self, Desk, Link};
use crate::service::State;
use crate::settings::Settings;
use crate::tailscale::Route;
use crate::theme::{self, main_button, palette, strong, title};
use crate::{icon, system, tray};
use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, ComboBox, CornerRadius, Frame, Key, Layout, Margin,
    RichText, ScrollArea, Spinner, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, ViewportBuilder,
    ViewportCommand, ViewportId, vec2,
};
use net::{Device, DeviceId, Pin};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub fn run(folder: &Path) -> crate::Result<()> {
    if tray::show_running(folder) {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Tether")
            .with_inner_size([860.0, 660.0])
            .with_min_inner_size([620.0, 560.0])
            .with_icon(egui::IconData {
                rgba: icon::rgba(64),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    let start = folder.to_path_buf();
    let result = eframe::run_native(
        "Tether",
        options,
        Box::new(move |creation| {
            let context = creation.egui_ctx.clone();
            theme::apply(&context);
            let backend = Backend::start(context.clone(), start.clone())
                .map_err(|error| error.to_string())?;
            let quitting = Arc::new(AtomicBool::new(false));
            tray::start(&start, {
                let quitting = quitting.clone();
                move |action| {
                    let command = match action {
                        tray::Action::Open => ViewportCommand::Visible(true),
                        tray::Action::Quit => {
                            quitting.store(true, Ordering::Relaxed);
                            ViewportCommand::Close
                        }
                    };
                    context.send_viewport_cmd_to(ViewportId::ROOT, command);
                    if let tray::Action::Open = action {
                        for command in [ViewportCommand::Minimized(false), ViewportCommand::Focus] {
                            context.send_viewport_cmd_to(ViewportId::ROOT, command);
                        }
                    }
                    context.request_repaint_of(ViewportId::ROOT);
                }
            });
            Ok(Box::new(App::new(backend, quitting)))
        }),
    );
    tray::remove(folder);
    Ok(result?)
}

/// Pages other than Home are one column of this width.
const COLUMN: f32 = 600.0;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Pair,
    ThisDevice,
    Settings,
}

struct App {
    backend: Backend,
    quitting: Arc<AtomicBool>,
    page: Page,
    /// The device in the middle of Home, if the user has chosen one.
    shown: Option<DeviceId>,
    /// What the user has chosen and typed so far on the pairing page.
    chosen: Option<DeviceId>,
    address: String,
    pin: String,
    mistake: Option<&'static str>,
    /// The device that the user wants to forget, until they confirm.
    forgetting: Option<DeviceId>,
    /// The displays of this machine, for the settings.
    displays: Vec<String>,
    is_laptop: bool,
    /// Whether the title bar has the dark colors, once it has any.
    dark_title_bar: Option<bool>,
}

fn displays() -> Vec<String> {
    (0..)
        .map_while(|index| media::Display::find(index).ok())
        .enumerate()
        .map(|(index, display)| {
            let size = display.rect().unwrap_or_default();
            let (width, height) = (size.right - size.left, size.bottom - size.top);
            let hz = display.refresh_hz();
            format!("{}: {width}x{height}, {hz} Hz", index + 1)
        })
        .collect()
}

impl App {
    fn new(backend: Backend, quitting: Arc<AtomicBool>) -> Self {
        Self {
            backend,
            quitting,
            page: Page::Home,
            shown: None,
            chosen: None,
            address: String::new(),
            pin: String::new(),
            mistake: None,
            forgetting: None,
            displays: displays(),
            is_laptop: system::is_laptop(),
            dark_title_bar: None,
        }
    }

    fn open(&mut self, page: Page) {
        self.page = page;
        self.forgetting = None;
        if page == Page::Pair {
            self.chosen = None;
            self.pin.clear();
            self.mistake = None;
            self.backend.state().pairing = Pairing::Idle;
        }
        if page == Page::Settings {
            self.displays = displays();
        }
    }

    /// What to call this device.
    fn this(&self) -> &'static str {
        if self.is_laptop {
            "this laptop"
        } else {
            "this PC"
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        let closing = context.input(|i| i.viewport().close_requested());
        if closing && !self.quitting.load(Ordering::Relaxed) && self.backend.settings().tray {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            context.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let dark = ui.visuals().dark_mode;
        if self.dark_title_bar != Some(dark) {
            self.dark_title_bar = Some(dark);
            let palette = palette(ui);
            system::color_title_bar(palette.ground, palette.quiet);
        }
        let frame = Frame::central_panel(ui.style()).inner_margin(Margin::symmetric(24, 4));
        CentralPanel::default().frame(frame).show(ui, |ui| {
            centered(ui, "menu", |ui| {
                let this = if self.is_laptop {
                    "This laptop"
                } else {
                    "This PC"
                };
                for (page, name) in [
                    (Page::Home, "Home"),
                    (Page::ThisDevice, this),
                    (Page::Settings, "Settings"),
                ] {
                    if theme::menu_item(ui, name, self.page == page).clicked() {
                        self.open(page);
                    }
                }
            });
            ScrollArea::vertical()
                .auto_shrink(false)
                .id_salt(self.page as u8)
                .show(ui, |ui| {
                    self.message(ui);
                    if self.page == Page::Home {
                        return self.home(ui);
                    }
                    column(ui, |ui| match self.page {
                        Page::Pair => self.pair(ui),
                        Page::ThisDevice => self.this_device(ui),
                        Page::Settings | Page::Home => self.settings(ui),
                    });
                });
        });
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.backend.shut_down();
    }
}

/// Puts a row in the middle. How wide it is, only the previous frame can tell.
fn centered<R>(ui: &mut Ui, name: &str, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.id().with(name);
    let known: Option<f32> = ui.data(|data| data.get_temp(id));
    let space = ((ui.available_width() - known.unwrap_or(0.0)) / 2.0).max(0.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(space);
        ui.spacing_mut().item_spacing.x = 8.0;
        let row = ui.scope(|ui| ui.horizontal(contents).inner);
        let width = row.response.rect.width();
        if known.is_none_or(|known| (known - width).abs() > 0.5) {
            ui.data_mut(|data| data.insert_temp(id, width));
            ui.ctx().request_discard("a row is centered");
        }
        row.inner
    })
    .inner
}

fn column(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let side = ((ui.available_width() - COLUMN) / 2.0).max(0.0);
    let space = ui.available_rect_before_wrap().shrink2(vec2(side, 0.0));
    ui.scope_builder(UiBuilder::new().max_rect(space), contents);
}

fn note(ui: &mut Ui, text: impl Into<String>) {
    let color = palette(ui).quiet;
    ui.label(RichText::new(text).size(13.0).color(color));
}

fn section(ui: &mut Ui, name: &str, explanation: &str) {
    ui.add_space(8.0);
    ui.label(title(name));
    if !explanation.is_empty() {
        note(ui, explanation);
    }
    ui.add_space(8.0);
}

/// A name and an explanation on the left, and controls on the right.
fn row(ui: &mut Ui, name: &str, explanation: &str, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.set_width((ui.available_width() - 250.0).max(120.0));
            ui.add_space(if explanation.is_empty() { 14.0 } else { 5.0 });
            ui.label(strong(name));
            if !explanation.is_empty() {
                note(ui, explanation);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), controls);
    });
    ui.separator();
}

fn switch(ui: &mut Ui, name: &str, explanation: &str, on: &mut bool) {
    row(ui, name, explanation, |ui| {
        theme::switch(ui, name, on);
        note(ui, if *on { "On" } else { "Off" });
    });
}

fn choice<T: Clone + PartialEq>(
    ui: &mut Ui,
    name: &str,
    explanation: &str,
    value: &mut T,
    all: &[(T, String)],
) {
    row(ui, name, explanation, |ui| {
        let current = all.iter().find(|(v, _)| v == value);
        let words = current.map_or("Other", |(_, words)| words);
        // Two lists may have the same name. With the same ID as well, neither would open.
        let response = ComboBox::from_id_salt((name, explanation))
            .width(210.0)
            // Shows all values. Behind a scroll bar, some would be easy to miss.
            .height(400.0)
            .selected_text(words)
            .show_ui(ui, |ui| {
                ui.spacing_mut().interact_size.y = 36.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                for (option, words) in all {
                    ui.selectable_value(value, option.clone(), words);
                }
            })
            .response;
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name);
            info.current_text_value = Some(words.into());
            info
        });
    });
}

/// No limit, and some values to choose from.
fn limits<T: Copy + Into<u32>>(none: &str, values: &[T], unit: &str) -> Vec<(Option<T>, String)> {
    let mut all = vec![(None, none.to_string())];
    all.extend(values.iter().map(|&v| {
        let number: u32 = v.into();
        (Some(v), format!("{number} {unit}"))
    }));
    all
}

const DIGIT: egui::Vec2 = vec2(44.0, 52.0);
const GAP: f32 = 8.0;

/// Six boxes with the digits so far. `next` marks the box that the next one goes to.
fn draw_digits(ui: &Ui, at: egui::Pos2, digits: &str, next: bool) {
    let palette = palette(ui);
    for index in 0..6 {
        let corner = at + vec2(index as f32 * (DIGIT.x + GAP), 0.0);
        let rect = egui::Rect::from_min_size(corner, DIGIT);
        ui.painter().rect_filled(rect, 10.0, palette.soft);
        if let Some(digit) = digits.get(index..=index) {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                digit,
                theme::digit(),
                palette.text,
            );
        }
        if next && index == digits.len().min(5) {
            let edge = Stroke::new(2.0, palette.accent);
            ui.painter()
                .rect_stroke(rect, 10.0, edge, StrokeKind::Inside);
        }
    }
}

fn digits_width() -> f32 {
    6.0 * DIGIT.x + 5.0 * GAP
}

/// One text field that looks like six boxes. Returns whether Enter was pressed in it.
fn code_field(ui: &mut Ui, pin: &mut String) -> (egui::Response, bool) {
    let size = vec2(digits_width(), DIGIT.y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let id = ui.id().with("code");
    let focused = ui.memory(|memory| memory.has_focus(id));
    draw_digits(ui, rect.min, pin, focused);
    // The real field lies on top and shows nothing of its own.
    let field = TextEdit::singleline(pin)
        .id(id)
        .font(theme::digit())
        .text_color(Color32::TRANSPARENT)
        .frame(Frame::NONE)
        .desired_width(size.x);
    let response = ui
        .scope(|ui| {
            ui.visuals_mut().text_cursor.stroke = Stroke::NONE;
            ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
            ui.put(rect, field)
        })
        .inner;
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Pairing code")
    });
    if response.changed() {
        pin.retain(|c| c.is_ascii_digit());
        pin.truncate(6);
    }
    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    (response, enter)
}

impl App {
    fn message(&self, ui: &mut Ui) {
        let mut state = self.backend.state();
        let Some(Message { text, is_error }) = &state.message else {
            return;
        };
        let palette = palette(ui);
        let color = if *is_error {
            palette.problem
        } else {
            palette.good
        };
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = ui.button("Close").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(strong(text.as_str()).color(color)).wrap());
                });
            });
        });
        ui.add_space(8.0);
        if close {
            state.message = None;
        }
    }

    fn home(&mut self, ui: &mut Ui) {
        let settings = self.backend.settings();
        let (devices, online, viewing, away, wakeable, waking, route) = {
            let state = self.backend.state();
            let mut online: Vec<_> = state.found.iter().map(|f| f.device.id).collect();
            online.extend(&state.away.awake);
            let reached = state.devices.iter().filter(|d| !online.contains(&d.id));
            let away: Vec<_> = reached
                .filter(|d| state.on_tailscale(d, &settings).is_some())
                .map(|d| d.id)
                .collect();
            online.extend(&away);
            let viewing = state
                .viewing
                .as_ref()
                .map(|v| (v.id, v.second_monitor, v.connected, v.status.clone()));
            (
                state.devices.clone(),
                online,
                viewing,
                away,
                state.away.wakeable.clone(),
                state.away.waking.map(|(id, _)| id),
                state.route(),
            )
        };
        let is_online = |device: &&Device| online.contains(&device.id);
        // The one in use, or the one that the user chose, or else one that is there.
        let used = viewing
            .as_ref()
            .map(|(id, ..)| *id)
            .or(waking)
            .or(self.shown);
        let device = devices
            .iter()
            .find(|d| Some(d.id) == used)
            .or_else(|| devices.iter().find(is_online))
            .or_else(|| devices.first());

        let connected = viewing.as_ref().filter(|(_, _, connected, _)| *connected);
        let link = match connected {
            None => Link::None,
            Some((_, true, ..)) => Link::Extended,
            Some((_, false, ..)) => Link::Mirrored,
        };
        let this = self.this();
        let desk = Desk {
            link,
            // Before the first pairing, the picture invites instead of reporting.
            online: device.is_none_or(|d| is_online(&d)) || connected.is_some(),
            laptop: self.is_laptop,
            words: if self.is_laptop {
                "This laptop"
            } else {
                "This PC"
            },
            animate: system::wants_animations(),
        };
        // The rows below keep their place, and the picture takes what is left.
        let others = devices.len().saturating_sub(1).min(2) as f32;
        let can_wake = |device: &Device| {
            !is_online(&device) && viewing.is_none() && wakeable.contains(&device.id)
        };
        let hint = if device.is_some_and(can_wake) {
            24.0
        } else {
            0.0
        };
        let height = (ui.available_height() - 250.0 - hint - others * 58.0).clamp(150.0, 330.0);
        scene::show(ui, palette(ui), &desk, height);
        ui.add_space(12.0);

        let Some(device) = device else {
            ui.vertical_centered(|ui| {
                ui.label(title("Bring in your other device"));
                note(
                    ui,
                    "Open Tether there as well. Then pair the two with a six-digit code.",
                );
            });
            ui.add_space(12.0);
            let pair = centered(ui, "first", |ui| main_button(ui, "Pair a device").clicked());
            if pair {
                self.open(Page::Pair);
            }
            return;
        };
        let name = &device.name;
        // Only discovery tells whether a device is there. Without it, trying is all we can do.
        let here = is_online(&device);
        let known = settings.addresses.get(&device.id.to_string());
        let reachable = here || known.is_some_and(|a| !a.is_empty());
        let over = match route {
            Some(Route::Direct) => ", direct over Tailscale",
            Some(Route::Relayed) => ", relayed by Tailscale, which adds much delay",
            None => "",
        };
        let with = |words: &str, numbers: &str| match numbers {
            "" => words.to_string(),
            _ => format!("{words}, {numbers}{over}"),
        };
        let (heading, status) = match (&viewing, connected) {
            (_, Some((_, true, _, numbers))) => {
                (format!("{name} and {this}"), with("One desktop", numbers))
            }
            (_, Some((.., numbers))) => (name.clone(), with("Connected", numbers)),
            (Some((.., status)), None) => (name.clone(), status.clone()),
            (None, _) if waking == Some(device.id) => {
                (name.clone(), "Waking. This can take a minute.".into())
            }
            (None, _) if away.contains(&device.id) => (name.clone(), "Online in Tailscale".into()),
            (None, _) if here => (name.clone(), "Online".into()),
            (None, _) => (name.clone(), "Off, or on another network".into()),
        };
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(egui::Label::new(title(heading)).truncate());
            let color = palette(ui).quiet;
            ui.label(RichText::new(status).color(color));
        });
        ui.add_space(12.0);
        let mut view = None;
        centered(ui, "actions", |ui| match &viewing {
            Some((_, second_monitor, ..)) => {
                let words = match (connected, second_monitor) {
                    (None, _) => "Cancel",
                    (_, true) => "Remove second monitor",
                    (_, false) => "Disconnect",
                };
                if main_button(ui, words).clicked() {
                    self.backend.stop_viewing();
                }
            }
            None if waking.is_some() => {
                if main_button(ui, "Cancel").clicked() {
                    self.backend.stop_waking();
                }
            }
            None => {
                ui.add_enabled_ui(reachable, |ui| {
                    if main_button(ui, &format!("Extend to {this}")).clicked() {
                        view = Some(true);
                    }
                    if ui.button(format!("Control {name}")).clicked() {
                        view = Some(false);
                    }
                });
                if can_wake(device) && ui.button("Wake").clicked() {
                    self.backend.wake(device);
                }
            }
        });
        if can_wake(device) {
            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                note(
                    ui,
                    "Wake needs a network cable there, and Wake-on-LAN on in its BIOS and Windows.",
                );
            });
        }
        if let Some(second_monitor) = view {
            self.backend.view(device.id, second_monitor);
        }

        ui.add_space(16.0);
        column(ui, |ui| {
            ui.separator();
            for other in devices.iter().filter(|d| d.id != device.id) {
                let words = if is_online(&other) {
                    "Online"
                } else {
                    "Not seen"
                };
                row(ui, &other.name, words, |ui| {
                    let free = viewing.is_none();
                    if ui.add_enabled(free, Button::new("Choose")).clicked() {
                        self.shown = Some(other.id);
                    }
                });
            }
            row(ui, "Another device", "", |ui| {
                if ui.button("Pair a device").clicked() {
                    self.open(Page::Pair);
                }
            });
        });
    }

    fn pair(&mut self, ui: &mut Ui) {
        section(
            ui,
            "Pair a device",
            "Each of the two then trusts the other.",
        );
        let settings = self.backend.settings();
        let (found, strangers, busy) = {
            let state = self.backend.state();
            if let Pairing::Done(name) = &state.pairing {
                let done = format!("{name} is paired.");
                let new = state.devices.last().map(|d| d.id);
                drop(state);
                ui.label(strong(done).color(palette(ui).good));
                ui.add_space(8.0);
                if main_button(ui, "Done").clicked() {
                    self.shown = new;
                    self.open(Page::Home);
                }
                return;
            }
            let paired = |id| state.devices.iter().any(|d| d.id == id);
            let new = state.found.iter().filter(|f| !paired(f.device.id));
            let found: Vec<_> = new.cloned().collect();
            (
                found,
                state.strangers(&settings),
                state.pairing == Pairing::Busy,
            )
        };
        ui.label(strong("1. Choose the device"));
        if self.chosen.is_none() && self.address.is_empty() && found.len() == 1 {
            self.chosen = Some(found[0].device.id);
        }
        ui.horizontal_wrapped(|ui| {
            for one in &found {
                let same = |f: &&net::discovery::Found| f.device.name == one.device.name;
                let words = if found.iter().filter(same).count() > 1 {
                    format!("{} at {}", one.device.name, one.addresses[0].ip())
                } else {
                    one.device.name.clone()
                };
                let chosen = self.chosen == Some(one.device.id);
                if ui.radio(chosen, words).clicked() {
                    self.chosen = Some(one.device.id);
                    self.address.clear();
                }
            }
            for peer in &strangers {
                let address = peer.address.to_string();
                let chosen = self.address.trim() == address;
                let words = format!("{} in Tailscale", peer.name);
                if ui.radio(chosen, words).clicked() {
                    self.address = address;
                    self.chosen = None;
                }
            }
            if found.is_empty() && strangers.is_empty() {
                ui.add(Spinner::new().size(18.0));
                note(ui, "Looking for devices with Tether open on this network");
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("Or type its IP address");
            let field = TextEdit::singleline(&mut self.address)
                .desired_width(160.0)
                .margin(Margin::symmetric(14, 10));
            ui.visuals_mut().widgets.inactive.corner_radius = CornerRadius::same(10);
            ui.visuals_mut().widgets.hovered.corner_radius = CornerRadius::same(10);
            if ui.add(field).labelled_by(label.id).changed() {
                self.chosen = None;
                self.mistake = None;
            }
        });
        ui.add_space(16.0);
        ui.label(strong("2. Type the code that it shows"));
        note(
            ui,
            "On that device, choose This laptop or This PC at the top, then Show a code.",
        );
        ui.add_space(4.0);
        let (field, enter) = code_field(ui, &mut self.pin);
        if field.changed() {
            self.mistake = None;
        }
        let problem = palette(ui).problem;
        if let Some(mistake) = self.mistake {
            ui.colored_label(problem, mistake);
        } else if let Pairing::Failed(error) = &self.backend.state().pairing {
            ui.colored_label(problem, format!("Not paired: {error}."));
        }
        ui.add_space(12.0);
        let mut back = false;
        let pressed = ui
            .horizontal(|ui| {
                let pressed = if busy {
                    ui.add(Spinner::new().size(18.0));
                    note(ui, "Pairing");
                    false
                } else {
                    main_button(ui, "Pair").clicked()
                };
                back = ui.button("Back").clicked();
                pressed
            })
            .inner;
        if back {
            return self.open(Page::Home);
        }
        if !busy && (pressed || enter) {
            let found = found.into_iter().find(|f| Some(f.device.id) == self.chosen);
            let target = match (found, self.address.trim().parse()) {
                (Some(found), _) => Some(Target::Found(found)),
                (None, Ok(ip)) => Some(Target::Address(ip)),
                (None, Err(_)) => None,
            };
            match (target, self.pin.parse::<Pin>()) {
                (Some(target), Ok(pin)) => {
                    self.mistake = None;
                    self.backend.pair(target, pin);
                    self.pin.clear();
                }
                (None, _) if self.address.is_empty() => self.mistake = Some("Choose a device."),
                (None, _) => self.mistake = Some("That is not an IP address."),
                (_, Err(_)) => self.mistake = Some("The code has six digits."),
            }
        }
    }

    fn this_device(&mut self, ui: &mut Ui) {
        let mut settings = self.backend.settings();
        let before = settings.clone();
        let (explanation, can_pair, pin, monitor, gamepad_driver, devices) = {
            let state = self.backend.state();
            let explanation = match (&state.share_problem, &state.viewed_by) {
                _ if !settings.share => format!("Nobody can view {}.", self.this()),
                (Some(problem), _) => problem.clone(),
                (None, Some(name)) => format!("{name} is connected now."),
                (None, None) => "Paired devices can view and control it.".into(),
            };
            let can_pair = settings.share && state.share_problem.is_none() && !state.reach.busy;
            (
                explanation,
                can_pair,
                state.pin.clone(),
                state.monitor,
                state.gamepad_driver,
                state.devices.clone(),
            )
        };
        section(ui, &crate::own_name(), "");
        switch(ui, "Allow connections", &explanation, &mut settings.share);
        let left = pin.map(|(pin, until)| (pin, until.saturating_duration_since(Instant::now())));
        match left {
            Some((pin, left)) if !left.is_zero() => {
                let digits = pin.to_string();
                let words = format!("Type this on the other device within {} s.", left.as_secs());
                row(ui, "Pairing code", &words, |ui| {
                    if ui.button("Hide").clicked() {
                        self.backend.hide_pin();
                    }
                });
                let size = vec2(digits_width(), DIGIT.y);
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
                draw_digits(ui, rect.min, &digits, false);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &digits)
                });
                ui.separator();
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
            _ => row(ui, "Pairing code", "Lets one new device pair.", |ui| {
                let button = ui.add_enabled(can_pair, Button::new("Show a code"));
                if button.clicked() {
                    self.backend.show_pin();
                }
            }),
        }
        self.reach_row(ui);
        let words = if monitor.in_use {
            "In use. It goes away when the other device leaves."
        } else {
            "Not in use."
        };
        row(ui, "Second monitor", words, |ui| {
            let ready = monitor.in_use && !monitor.busy;
            if ui.add_enabled(ready, Button::new("Remove")).clicked() {
                self.backend.remove_monitor();
            }
        });
        let (words, button) = match (monitor.busy, monitor.installed) {
            (true, _) => ("Working. Windows may ask for permission.", "Wait"),
            (_, true) => ("Installed.", "Uninstall"),
            (_, false) => ("Needed for a second monitor here.", "Install"),
        };
        row(ui, "Display driver", words, |ui| {
            let button = ui.add_enabled(!monitor.busy, Button::new(button));
            if button.clicked() {
                if monitor.installed {
                    self.backend.uninstall_driver();
                } else {
                    self.backend.install_driver();
                }
            }
        });
        let words = if monitor.speaker {
            "Installed. Carries this device's sound while another one controls it."
        } else {
            "Not installed. Its driver comes with Steam."
        };
        row(ui, "Virtual speaker", words, |ui| {
            let missing = !monitor.speaker && !monitor.busy;
            if ui.add_enabled(missing, Button::new("Install")).clicked() {
                self.backend.install_speaker();
            }
        });
        let words = if gamepad_driver {
            "Installed."
        } else {
            "Not installed. Needed to use the other device's controller here."
        };
        row(ui, "Gamepad driver", words, |ui| {
            if ui.button("Open its website").clicked() {
                self.backend.open_gamepad_page();
            }
        });
        self.kept_out_row(ui);
        for device in devices {
            row(ui, &device.name, "Paired", |ui| {
                if self.forgetting != Some(device.id) {
                    if ui.button("Forget").clicked() {
                        self.forgetting = Some(device.id);
                    }
                    return;
                }
                if ui.button("Keep").clicked() {
                    self.forgetting = None;
                }
                let really = RichText::new("Forget it").color(palette(ui).problem);
                if ui.button(really).clicked() {
                    self.backend.forget(device.id);
                    self.forgetting = None;
                }
            });
        }
        if settings != before {
            self.backend.change_settings(settings);
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        let has_service = self.backend.state().reach.service == State::Running;
        let mut settings: Settings = self.backend.settings();
        let before = settings.clone();
        section(
            ui,
            "Viewing another device",
            "Changes count from the next connection on.",
        );
        let rates = [10u16, 20, 40, 60, 80, 100, 150];
        choice(
            ui,
            "Highest bitrate",
            "Automatic adapts to the network.",
            &mut settings.view_mbps,
            &limits("Automatic", &rates, "Mbit/s"),
        );
        let frame_rates = [30u16, 60, 90, 120, 144];
        choice(
            ui,
            "Highest frame rate",
            "A second monitor also gets it as its refresh rate.",
            &mut settings.view_fps,
            &limits("Same as this screen", &frame_rates, "fps"),
        );
        choice(
            ui,
            "Video format",
            "AV1 needs an AMD card in the other device.",
            &mut settings.av1,
            &[(false, "HEVC".into()), (true, "AV1".into())],
        );
        choice(
            ui,
            "Display mode",
            "Ctrl+Alt+Shift+X changes it while viewing.",
            &mut settings.windowed,
            &[(false, "Full screen".into()), (true, "Window".into())],
        );
        switch(
            ui,
            "V-Sync",
            "Never tears, but adds a little delay.",
            &mut settings.vsync,
        );
        switch(
            ui,
            "Sound",
            "Plays the other device's sound here.",
            &mut settings.sound,
        );
        switch(
            ui,
            "View only",
            "Sends no keyboard, mouse and gamepad input.",
            &mut settings.view_only,
        );
        switch(
            ui,
            "Gamepads",
            "Controllers here also work on the other device.",
            &mut settings.gamepads,
        );
        switch(
            ui,
            "Send Windows shortcuts",
            "Off keeps the Windows key and Alt+Tab on this device.",
            &mut settings.windows_keys,
        );
        switch(
            ui,
            "Swap mouse buttons",
            "Left counts as right on the other device.",
            &mut settings.swap_buttons,
        );
        switch(
            ui,
            "Reverse scrolling",
            "The other device scrolls the other way.",
            &mut settings.reverse_scroll,
        );
        switch(
            ui,
            "Show measurements",
            "Ctrl+Alt+Shift+S changes it while viewing.",
            &mut settings.measurements,
        );
        switch(
            ui,
            "Match this screen",
            "Control only: the other screen takes this one's size and refresh rate until you leave.",
            &mut settings.match_screen,
        );
        switch(
            ui,
            "Shared clipboard",
            "Copy on one device, paste on the other: text, pictures, files, folders.",
            &mut settings.clipboard,
        );

        section(
            ui,
            "Being viewed",
            "Changes count from the next connection on.",
        );
        let displays: Vec<_> = (0..).zip(self.displays.iter().cloned()).collect();
        choice(
            ui,
            "Display",
            "The one that others see.",
            &mut settings.share_display,
            &displays,
        );
        choice(
            ui,
            "Highest frame rate",
            "",
            &mut settings.share_fps,
            &limits("Same as the screens", &frame_rates.map(u32::from), "fps"),
        );
        let rates = rates.map(u32::from);
        choice(
            ui,
            "Highest bitrate",
            "The lower of the two devices' limits counts.",
            &mut settings.share_mbps,
            &limits("No limit", &rates, "Mbit/s"),
        );
        switch(
            ui,
            "Ignore the viewer's input",
            "Others can look, but not control.",
            &mut settings.share_view_only,
        );
        if has_service {
            // The service's agent has too many rights to read files for others.
            let words = "Not while this device can be reached before sign-in.";
            row(ui, "Shared clipboard", words, |ui| note(ui, "Off"));
        } else {
            switch(
                ui,
                "Shared clipboard",
                "Works if the other device has it on too.",
                &mut settings.share_clipboard,
            );
        }

        section(ui, "Tether", "");
        switch(
            ui,
            "Keep running when closed",
            "Stays beside the clock, so that others can connect.",
            &mut settings.tray,
        );
        if settings != before {
            self.backend.change_settings(settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

    const NAME: &str = "Highest bitrate";

    /// Draws the two lists of the settings that have the same name. Returns all words on screen.
    fn draw(
        context: &egui::Context,
        values: &mut [Option<u32>; 2],
        events: Vec<Event>,
    ) -> Vec<(String, Pos2)> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(860.0, 1200.0))),
            events,
            ..Default::default()
        };
        let rates = [10u32, 20, 40, 60, 80, 100, 150];
        let output = context.run_ui(input, |ui| {
            let [first, second] = values;
            let all = limits("Automatic", &rates, "Mbit/s");
            choice(ui, NAME, "Viewing", first, &all);
            let all = limits("No limit", &rates, "Mbit/s");
            choice(ui, NAME, "Being viewed", second, &all);
        });
        let texts = output.shapes.into_iter().filter_map(|s| match s.shape {
            Shape::Text(t) => Some((
                t.galley.text().to_string(),
                t.visual_bounding_rect().center(),
            )),
            _ => None,
        });
        texts.collect()
    }

    fn click(
        context: &egui::Context,
        values: &mut [Option<u32>; 2],
        at: Pos2,
    ) -> Vec<(String, Pos2)> {
        draw(context, values, vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            draw(context, values, vec![event]);
        }
        // A list that opens needs a few frames to find its size and place.
        for _ in 0..4 {
            draw(context, values, vec![]);
        }
        draw(context, values, vec![])
    }

    fn find(texts: &[(String, Pos2)], what: &str) -> Pos2 {
        let found = texts.iter().rev().find(|(text, _)| text == what);
        found.unwrap_or_else(|| panic!("no {what} in {texts:?}")).1
    }

    #[test]
    fn lists_with_the_same_name_open_and_choose_on_their_own() {
        for (index, closed) in ["Automatic", "No limit"].into_iter().enumerate() {
            let context = egui::Context::default();
            theme::apply(&context);
            let mut values = [None; 2];
            draw(&context, &mut values, vec![]);
            let texts = draw(&context, &mut values, vec![]);
            let texts = click(&context, &mut values, find(&texts, closed));
            for words in ["10 Mbit/s", "150 Mbit/s"] {
                let count = texts.iter().filter(|(text, _)| text == words).count();
                assert_eq!(count, 1, "{words} in {texts:?}");
            }
            click(&context, &mut values, find(&texts, "40 Mbit/s"));
            let mut expected = [None; 2];
            expected[index] = Some(40);
            assert_eq!(values, expected);
        }
    }
}
