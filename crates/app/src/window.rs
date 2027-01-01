//! The window. It draws what the backend knows, and passes on what the user wants.

mod browsers;
pub mod code;
mod home;
mod panel;
mod reach;

use crate::backend::{Backend, Message, Pairing, Target};
use crate::scene::{self, Sky};
use crate::settings::Settings;
use crate::theme::{self, heading, main_button, palette, strong};
use crate::{autostart, icon, system, tray};
use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, ComboBox, CornerRadius, Frame, Key, Layout, Margin,
    Rect, RichText, ScrollArea, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, ViewportBuilder,
    ViewportCommand, ViewportId, vec2,
};
use home::Now;
use net::{DeviceId, Pin};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Shows the window, unless it starts quietly beside the clock.
pub fn run(folder: &Path, quiet: bool) -> crate::Result<()> {
    if quiet && tray::is_running(folder) || !quiet && tray::show_running(folder) {
        return Ok(());
    }
    host::speaker::start(folder);
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Tether")
            .with_inner_size([960.0, 700.0])
            .with_min_inner_size([760.0, 560.0])
            .with_active(!quiet)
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
            // The library shows the window after the first frame, come what may.
            let windows = system::WindowThread::current();
            if quiet {
                windows.cloak(true);
            }
            let backend = Backend::start(context.clone(), start.clone())
                .map_err(|error| error.to_string())?;
            let quitting = Arc::new(AtomicBool::new(false));
            tray::start(&start, {
                let quitting = quitting.clone();
                move |action| {
                    windows.cloak(false);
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
            Ok(Box::new(App::new(backend, quitting, quiet)))
        }),
    );
    tray::remove(folder);
    Ok(result?)
}

/// How often to ask the network which devices are there, on the pairing page.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
/// Pages other than Home are a sheet of this width, on the right.
const SHEET: f32 = 600.0;
/// Beside it, the device needs at least this. Otherwise the sheet takes all.
const ASIDE: f32 = 280.0;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Pair,
    Why,
    ThisDevice,
    Panel,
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
    looked: Option<Instant>,
    address: String,
    pin: String,
    mistake: Option<&'static str>,
    /// The device that the user wants to forget, until they confirm.
    forgetting: Option<DeviceId>,
    /// The device that gets another name, and what the user has typed.
    renaming: Option<(DeviceId, String)>,
    /// The device whose rights are shown.
    allowing: Option<DeviceId>,
    /// The displays of this machine, for the settings.
    displays: Vec<String>,
    is_laptop: bool,
    panel: panel::Draft,
    /// The group of settings to scroll to.
    jump: Option<&'static str>,
    /// What the title bar has the colors of: dark mode, and night.
    title_bar: Option<(bool, bool)>,
    /// Hide the window as soon as the library has shown it.
    quiet: bool,
    /// The user has read that another device has a newer version.
    knows_of_newer: bool,
    /// Whether Tether starts with Windows, as of when the settings were opened.
    with_windows: bool,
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
    fn new(backend: Backend, quitting: Arc<AtomicBool>, quiet: bool) -> Self {
        Self {
            backend,
            quitting,
            page: Page::Home,
            shown: None,
            chosen: None,
            looked: None,
            address: String::new(),
            pin: String::new(),
            mistake: None,
            forgetting: None,
            renaming: None,
            allowing: None,
            displays: displays(),
            is_laptop: system::is_laptop(),
            panel: panel::Draft::default(),
            jump: None,
            title_bar: None,
            quiet,
            knows_of_newer: false,
            with_windows: false,
        }
    }

    fn open(&mut self, page: Page) {
        if page != Page::Why {
            self.backend.state().why = None;
        }
        if page == Page::Pair || self.page == Page::Pair {
            self.backend.show_request(page == Page::Pair);
        }
        self.page = page;
        self.jump = None;
        self.forgetting = None;
        self.renaming = None;
        self.allowing = None;
        if page == Page::Pair {
            self.chosen = None;
            self.pin.clear();
            self.mistake = None;
            self.backend.state().pairing = Pairing::Idle;
        }
        if page == Page::Panel {
            // Read the file again.
            self.panel = panel::Draft::default();
        }
        if page == Page::Settings {
            self.displays = displays();
            self.with_windows = autostart::is_on();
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
        if std::mem::take(&mut self.quiet) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Visible(false));
        }
        let now = self.now();
        let sky = now.sky(self.chosen(&now));
        let title_bar = (ui.visuals().dark_mode, sky == Sky::Night);
        if self.title_bar != Some(title_bar) {
            self.title_bar = Some(title_bar);
            let back = if title_bar.1 {
                &theme::NIGHT
            } else {
                &palette(ui).back
            };
            system::color_title_bar(back.sky, back.words);
        }
        CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
            let all = ui.max_rect();
            let animate = system::wants_animations();
            let words = scene::backdrop(ui, all, palette(ui), sky, animate);
            self.menu(ui, all);
            if self.page == Page::Home {
                ui.ctx()
                    .animate_bool_with_time(ui.id().with("sheet"), false, 0.0);
                return self.home(ui, &now, all, words);
            }
            let wide = all.width() >= SHEET + ASIDE;
            let left = if wide {
                all.right() - SHEET
            } else {
                all.left()
            };
            if wide {
                self.aside(ui, &now, all.with_max_x(left), words);
            }
            let sheet = all.with_min_x(left).with_min_y(all.top() + home::TOP + 4.0);
            self.sheet(ui, &now, sheet, wide && animate);
        });
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.backend.shut_down();
    }
}

impl App {
    fn menu(&mut self, ui: &mut Ui, all: Rect) {
        let this = if self.is_laptop {
            "This laptop"
        } else {
            "This PC"
        };
        let current = match self.page {
            Page::Pair | Page::Why => Page::Home,
            page => page,
        };
        let space = all.with_min_y(all.top() + 8.0);
        let colors = palette(ui);
        let mut chosen = None;
        ui.scope_builder(UiBuilder::new().max_rect(space), |ui| {
            centered(ui, "menu", |ui| {
                Frame::new()
                    .fill(colors.ground)
                    .corner_radius(26)
                    .inner_margin(Margin::same(4))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (page, name) in [
                            (Page::Home, "Home"),
                            (Page::ThisDevice, this),
                            (Page::Panel, "Panel"),
                            (Page::Settings, "Settings"),
                        ] {
                            let on = current == page;
                            if theme::segment(ui, None, name, on, colors.soft).clicked() {
                                chosen = Some(page);
                            }
                        }
                    });
            });
        });
        if let Some(page) = chosen {
            self.open(page);
        }
    }

    /// Any page but Home. It comes in from the right, over the landscape.
    fn sheet(&mut self, ui: &mut Ui, now: &Now, rect: Rect, animate: bool) {
        let time = if animate { 0.25 } else { 0.0 };
        let id = ui.id().with("sheet");
        let way = ui.ctx().animate_bool_with_time(id, true, time);
        let rect = rect.translate(vec2(40.0 * (1.0 - way).powi(3), 0.0));
        let corners = CornerRadius {
            nw: if animate { 28 } else { 0 },
            ..CornerRadius::ZERO
        };
        ui.painter().rect_filled(rect, corners, palette(ui).ground);
        let inside = Rect::from_min_max(rect.min + vec2(28.0, 14.0), rect.max - vec2(8.0, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(inside), |ui| {
            if self.page == Page::Settings {
                self.groups(ui);
            }
            ScrollArea::vertical()
                .auto_shrink(false)
                .id_salt(self.page as u8)
                .show(ui, |ui| {
                    // The scroll bar must not lie on the controls.
                    ui.set_max_width(ui.available_width() - 16.0);
                    self.message(ui);
                    match self.page {
                        Page::Pair => self.pair(ui),
                        Page::Why => self.why(ui, now),
                        Page::ThisDevice => self.this_device(ui, now),
                        Page::Panel => self.panel(ui),
                        Page::Settings | Page::Home => self.settings(ui),
                    }
                    ui.add_space(24.0);
                });
        });
    }

    /// Leads to each group of the settings.
    fn groups(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        ui.allocate_ui(vec2(width, 40.0), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.spacing_mut().interact_size.y = 40.0;
                ui.spacing_mut().button_padding.x = 8.0;
                for name in GROUPS {
                    let words = RichText::new(name).size(14.0).color(palette(ui).quiet);
                    let button = Button::new(words).frame_when_inactive(false);
                    if ui.add(button).clicked() {
                        self.jump = Some(name);
                    }
                }
            });
        });
    }

    /// The beginning of a group of the settings.
    fn group(&mut self, ui: &mut Ui, name: &'static str, explanation: &str) {
        let top = ui.cursor().min;
        section(ui, name, explanation);
        if self.jump == Some(name) {
            self.jump = None;
            let line = Rect::from_min_size(top, vec2(1.0, 1.0));
            ui.scroll_to_rect(line, Some(Align::Min));
        }
    }
}

const TETHER: &str = "Tether";
const MOUSE: &str = "Shared mouse";
const PICTURE: &str = "Picture and sound";
const CONTROL: &str = "Control";
const BEING_VIEWED: &str = "Being viewed";
const SHORTCUTS: &str = "Shortcuts";
const GROUPS: [&str; 6] = [TETHER, MOUSE, PICTURE, CONTROL, BEING_VIEWED, SHORTCUTS];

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

fn note(ui: &mut Ui, text: impl Into<String>) {
    let color = palette(ui).quiet;
    ui.label(RichText::new(text).size(13.0).color(color));
}

fn section(ui: &mut Ui, name: &str, explanation: &str) {
    ui.add_space(12.0);
    ui.label(heading(name));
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
            ui.set_width((ui.available_width() - 236.0).max(120.0));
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
        // Also with some in the list, since the right one may still come. Only while one looks at it.
        if self.looked.is_none_or(|at| at.elapsed() >= LOOK_AGAIN) {
            self.looked = Some(Instant::now());
            self.backend.look_for_devices();
        }
        ui.ctx().request_repaint_after(LOOK_AGAIN);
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
                theme::busy(ui);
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
                    theme::busy(ui);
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
        let request = self.backend.state().request.clone();
        if let Some(request) = request.filter(|_| !busy) {
            ui.add_space(20.0);
            ui.label(strong("Or let a phone do it"));
            let words = "In Tether on the phone, scan this, and then the picture beside the other \
                         device's code.";
            note(ui, words);
            ui.add_space(4.0);
            code::qr(ui, &request, words);
        }
    }

    fn this_device(&mut self, ui: &mut Ui, now: &Now) {
        let mut settings = self.backend.settings();
        let before = settings.clone();
        let (explanation, can_pair, code, monitor, gamepad_driver) = {
            let state = self.backend.state();
            let explanation = match (&state.share_problem, &state.viewers[..]) {
                _ if !settings.share => format!("Nobody can view {}.", self.this()),
                (Some(problem), _) => problem.clone(),
                (None, [device]) => format!("{} is connected now.", settings.name(device)),
                (None, [_, ..]) => {
                    let names: Vec<_> = state.viewers.iter().map(|d| settings.name(d)).collect();
                    format!("Connected now: {}.", names.join(", "))
                }
                (None, []) => "Paired devices can view and control it.".into(),
            };
            let can_pair = settings.share && state.share_problem.is_none() && !state.reach.busy;
            (
                explanation,
                can_pair,
                state.code.clone(),
                state.monitor,
                state.gamepad_driver,
            )
        };
        section(ui, &crate::own_name(), "");
        switch(ui, "Allow connections", &explanation, &mut settings.share);
        match code.filter(|code| !code.is_over()) {
            Some(code) => {
                let how = "Type this on the other device";
                let scan = "Or scan this in Tether on a phone.";
                if code::show(ui, "Pairing code", &code, how, scan) {
                    self.backend.hide_pin();
                }
            }
            None => row(ui, "Pairing code", "Lets one new device pair.", |ui| {
                let button = ui.add_enabled(can_pair, Button::new("Show a code"));
                if button.clicked() {
                    self.backend.show_pin();
                }
            }),
        }
        self.reach_row(ui);
        self.kept_out_row(ui);
        if !now.devices.is_empty() {
            section(ui, "Paired devices", "");
        }
        for device in &now.devices {
            self.device_row(ui, now, device);
        }
        self.browser_rows(ui, &mut settings);
        section(ui, "Parts", "");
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
        if monitor.only_one {
            let words = "The driver has one display, so one device at a time can have one.";
            row(ui, "More second monitors", words, |ui| {
                let ready = !monitor.in_use && !monitor.busy;
                if ui
                    .add_enabled(ready, Button::new("Allow several"))
                    .clicked()
                {
                    self.backend.prepare_driver();
                }
            });
        }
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
        if settings != before {
            self.backend.change_settings(settings);
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        let mut settings: Settings = self.backend.settings();
        let before = settings.clone();
        let next_time = "Changes count from the next connection on.";
        let rates = [10u16, 20, 40, 60, 80, 100, 150];
        let frame_rates = [30u16, 60, 90, 120, 144];
        self.group(ui, TETHER, "");
        let with_windows = self.with_windows;
        switch(
            ui,
            "Start with Windows",
            "Opens quietly beside the clock.",
            &mut self.with_windows,
        );
        if self.with_windows != with_windows
            && let Err(error) = autostart::set(self.with_windows)
        {
            self.with_windows = with_windows;
            let text = format!("Windows did not accept the change: {error}");
            self.backend.state().fail(text);
        }
        switch(
            ui,
            "Keep running when closed",
            "Stays beside the clock, so that others can connect.",
            &mut settings.tray,
        );

        let words = "Puts a file on your desktop that tells what has happened. It is not sent.";
        row(ui, "Save a report", words, |ui| {
            if ui.button("Save").clicked() {
                self.backend.save_report();
            }
        });

        self.group(
            ui,
            MOUSE,
            "One mouse and keyboard for up to five devices, one at each side of this one.",
        );
        switch(
            ui,
            "Start by itself",
            "Whenever a device from last time is on this network.",
            &mut settings.mouse_by_itself,
        );
        choice(
            ui,
            "Crossing the edge",
            "A push keeps scroll bars at the edge in reach.",
            &mut settings.share_mouse_push,
            &[(true, "After a push".into()), (false, "At once".into())],
        );
        switch(
            ui,
            "Stay in full-screen games",
            "The mouse then leaves only with Ctrl+Alt+Shift+Z.",
            &mut settings.share_mouse_games,
        );
        switch(
            ui,
            "Files over the edge",
            "Drag them against the edge, let go on the field there, and paste them on the other device.",
            &mut settings.share_mouse_files,
        );
        switch(
            ui,
            "Controllers go along",
            "To other PCs that have the gamepad driver.",
            &mut settings.share_mouse_pads,
        );
        self.group(ui, PICTURE, next_time);
        choice(
            ui,
            "Highest bitrate",
            "Automatic adapts to the network.",
            &mut settings.view_mbps,
            &limits("Automatic", &rates, "Mbit/s"),
        );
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
        switch(
            ui,
            "HDR",
            "When both screens show HDR. Needs HEVC, and Tether 0.4.8 on both devices.",
            &mut settings.hdr,
        );
        switch(
            ui,
            "Sharper colored text",
            "Twice the work for both graphics cards, so more delay.",
            &mut settings.sharp_colors,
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
            "Microphone",
            "Programs on the other device hear you. Needs Steam's virtual microphone there.",
            &mut settings.microphone,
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

        self.group(ui, CONTROL, next_time);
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
            "Shared clipboard",
            "Copy on one device, paste on the other: text, pictures, files, folders.",
            &mut settings.clipboard,
        );

        self.group(ui, BEING_VIEWED, next_time);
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
        switch(
            ui,
            "Shared clipboard",
            "Works if the other device has it on too.",
            &mut settings.share_clipboard,
        );

        self.group(
            ui,
            SHORTCUTS,
            "While viewing another device or sharing the mouse.",
        );
        for (name, keys) in [
            (
                "Bring the mouse and keyboard back, or give them away",
                "Ctrl+Alt+Shift+Z",
            ),
            ("Show measurements", "Ctrl+Alt+Shift+S"),
            ("Full screen or window", "Ctrl+Alt+Shift+X"),
            ("The other device's next screen", "Ctrl+Alt+Shift+D"),
            ("Pause, and go on", "Ctrl+Alt+Shift+Q"),
            ("Stop viewing", "Ctrl+Alt+Shift+W"),
        ] {
            row(ui, name, "", |ui| note(ui, keys));
        }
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
