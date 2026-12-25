//! The page that decides what a phone may see and do here, with the user's shortcuts and their
//! Discord application.

use super::{App, note, row, section, switch};
use crate::system;
use crate::theme::{main_button, palette, strong};
use ::panel::config::{Config, ICONS, Shortcut, Step};
use ::panel::{discord, parse_keys};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, DragValue, Layout, Margin, Painter, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, vec2,
};
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NODEREFERENCELINKS, FileOpenDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};

/// The panel refuses more than these too.
const MAX_STEPS: usize = 32;
const MAX_WAIT: u32 = 30_000;
const MAX_NAME: usize = 40;
const MAX_SHORTCUTS: usize = 100;

const FILE: &str = "panel.json";
const DISCORD_PAGE: &str = "https://discord.com/developers/applications";
/// What the user has to do there, in this order.
const DISCORD_STEPS: [&str; 5] = [
    "1. Open Discord's page for developers and sign in.",
    "2. Press New Application, give it any name, such as Tether, and create it.",
    "3. Open OAuth2 on the left. Under Redirects, add http://127.0.0.1 and save.",
    "4. Copy the Client ID from the same page into the first field here.",
    "5. Press Reset Secret there, copy the new secret, and paste it into the second field.",
];

/// What the page has read, and what the user is typing.
#[derive(Default)]
pub(super) struct Draft {
    /// Nothing before the first look. An error if the file is damaged.
    config: Option<Result<Config, String>>,
    editing: Option<Editing>,
    application: Option<Application>,
    has_secret: bool,
    /// What went wrong while saving.
    mistake: Option<String>,
    starting_over: bool,
    forgetting: bool,
}

struct Editing {
    /// Its place in the list, or none if it is new.
    index: Option<usize>,
    shortcut: Shortcut,
    mistake: Option<String>,
    removing: bool,
    /// The step that waits for a file, until the user has chosen one.
    choosing: Option<(usize, Receiver<Option<String>>)>,
    /// The page above was somewhere else.
    just_opened: bool,
}

/// The Discord application, as typed.
struct Application {
    id: String,
    secret: String,
    mistake: Option<String>,
}

impl App {
    pub(super) fn panel(&mut self, ui: &mut Ui) {
        let folder = self.backend.folder().to_path_buf();
        if self.panel.edit(ui, &folder) {
            return;
        }
        let mut settings = self.backend.settings();
        let before = settings.clone();
        section(ui, "Panel", "What a paired phone may see and do here.");
        let words = match (settings.share, settings.share_view_only) {
            (false, _) => format!(
                "Nobody can connect while {} allows no connections.",
                self.this()
            ),
            (_, true) => {
                "Phones can only look, because the viewer's input is ignored in Settings.".into()
            }
            _ => format!(
                "Shows {} on a paired phone, also while another device is streaming.",
                self.this()
            ),
        };
        switch(ui, "Panel", &words, &mut settings.share_panel);
        if settings != before {
            self.backend.change_settings(settings);
        }
        self.panel.page(ui, &folder);
    }
}

fn problem(ui: &mut Ui, words: &str) {
    let color = palette(ui).problem;
    ui.label(strong(words).color(color));
}

impl Draft {
    fn page(&mut self, ui: &mut Ui, folder: &Path) {
        if self.config.is_none() {
            self.config = Some(Config::load(folder).map_err(|error| error.to_string()));
            self.has_secret = discord::has_secret(folder);
        }
        if let Some(words) = &self.mistake {
            problem(ui, words);
        }
        let config = match &self.config {
            Some(Ok(config)) => config.clone(),
            Some(Err(why)) => {
                let why = why.clone();
                return self.damaged(ui, folder, &why);
            }
            None => return,
        };
        let mut changed = config.clone();
        permissions(ui, &mut changed);
        self.shortcuts(ui, &mut changed);
        self.discord(ui, folder, &mut changed);
        if changed != config {
            self.save(folder, changed);
        }
    }

    /// The page goes on with what is on the disk, so a change that was not saved is not shown.
    fn save(&mut self, folder: &Path, config: Config) -> bool {
        match config.save(folder) {
            Ok(()) => {
                self.config = Some(Ok(config));
                self.mistake = None;
                true
            }
            Err(error) => {
                self.mistake = Some(format!("This could not be saved. {error}"));
                false
            }
        }
    }

    fn damaged(&mut self, ui: &mut Ui, folder: &Path, why: &str) {
        problem(ui, "The panel's settings cannot be read.");
        let words = format!(
            "Nothing was changed. The file is {}. {why}",
            folder.join(FILE).display()
        );
        note(ui, words);
        ui.add_space(8.0);
        let words = "Keeps the damaged file under another name, and begins with new settings.";
        row(ui, "Start over", words, |ui| {
            if !self.starting_over {
                if ui.button("Start over").clicked() {
                    self.starting_over = true;
                }
                if ui.button("Try again").clicked() {
                    self.config = None;
                    self.mistake = None;
                }
                return;
            }
            if ui.button("Cancel").clicked() {
                self.starting_over = false;
            }
            let really = RichText::new("Start over").color(palette(ui).problem);
            if ui.button(really).clicked() {
                self.starting_over = false;
                match set_aside(folder) {
                    Ok(()) => {
                        self.config = None;
                        self.mistake = None;
                    }
                    Err(error) => {
                        self.mistake = Some(format!("The file could not be renamed. {error}"));
                    }
                }
            }
        });
    }

    fn shortcuts(&mut self, ui: &mut Ui, config: &mut Config) {
        ui.add_space(24.0);
        section(
            ui,
            "Shortcuts",
            "Only this device can change them. A phone can press them, nothing else.",
        );
        let count = config.shortcuts.len();
        let mut change = None;
        let mut swap = None;
        for (index, shortcut) in config.shortcuts.iter().enumerate() {
            ui.push_id(index, |ui| {
                listed(ui, shortcut, |ui| {
                    let name = &shortcut.name;
                    if named(ui, true, "Change", &format!("Change {name}")).clicked() {
                        change = Some(index);
                    }
                    let last = index + 1 == count;
                    if named(ui, !last, "↓", &format!("Move {name} down")).clicked() {
                        swap = Some((index, index + 1));
                    }
                    if named(ui, index > 0, "↑", &format!("Move {name} up")).clicked() {
                        swap = Some((index - 1, index));
                    }
                });
            });
        }
        if let Some((a, b)) = swap {
            config.shortcuts.swap(a, b);
        }
        ui.add_space(8.0);
        if count >= MAX_SHORTCUTS {
            note(ui, "There is no room for more.");
        } else if main_button(ui, "Add a shortcut").clicked() {
            let shortcut = Shortcut {
                id: new_id(&config.shortcuts),
                icon: ICONS[0].into(),
                ..Shortcut::default()
            };
            self.editing = Some(Editing::new(None, shortcut));
        }
        if let Some(index) = change {
            let shortcut = config.shortcuts[index].clone();
            self.editing = Some(Editing::new(Some(index), shortcut));
        }
    }

    /// Shows the editor in place of the page, if a shortcut is open in it.
    fn edit(&mut self, ui: &mut Ui, folder: &Path) -> bool {
        let Some(editing) = &mut self.editing else {
            return false;
        };
        let result = editing.show(ui);
        if let Some(words) = &self.mistake {
            problem(ui, words);
        }
        let Some(Ok(config)) = &self.config else {
            self.editing = None;
            return true;
        };
        let mut config = config.clone();
        let index = editing
            .index
            .filter(|index| *index < config.shortcuts.len());
        match (result, index) {
            (Ending::None, _) => return true,
            (Ending::Cancel, _) | (Ending::Remove, None) => {
                self.editing = None;
                self.mistake = None;
                return true;
            }
            (Ending::Remove, Some(index)) => {
                config.shortcuts.remove(index);
            }
            (Ending::Save, Some(index)) => config.shortcuts[index] = tidy(&editing.shortcut),
            (Ending::Save, None) => config.shortcuts.push(tidy(&editing.shortcut)),
        }
        // What the user typed stays if it cannot be saved.
        if self.save(folder, config) {
            self.editing = None;
        }
        true
    }

    fn discord(&mut self, ui: &mut Ui, folder: &Path, config: &mut Config) {
        ui.add_space(24.0);
        section(
            ui,
            "Discord",
            "Shows who is in the voice channel, and mutes you. Needs a small free Discord \
             application of your own. This takes about five minutes, once.",
        );
        let is_set_up = self.has_secret && is_discord_id(&config.discord_id);
        if is_set_up {
            let words = "Discord itself asks once whether Tether may do this.";
            switch(ui, "Show Discord", words, &mut config.discord);
        }
        if self.application.is_some() {
            return self.application(ui, folder, config);
        }
        let (name, words) = if is_set_up {
            (
                "Your application",
                format!("Client ID {}", config.discord_id),
            )
        } else {
            let words = "Tether shows each step and what to copy.";
            ("Not set up", words.to_string())
        };
        row(ui, name, &words, |ui| {
            if self.forgetting {
                if ui.button("Keep").clicked() {
                    self.forgetting = false;
                }
                let really = RichText::new("Remove it").color(palette(ui).problem);
                if ui.button(really).clicked() {
                    self.forgetting = false;
                    match discord::forget(folder) {
                        Ok(()) => {
                            self.has_secret = false;
                            config.discord = false;
                            config.discord_id.clear();
                        }
                        Err(error) => {
                            self.mistake = Some(format!("This could not be removed. {error}"));
                        }
                    }
                }
                return;
            }
            let button = if is_set_up { "Change" } else { "Set up" };
            if ui.button(button).clicked() {
                self.application = Some(Application {
                    id: config.discord_id.clone(),
                    secret: String::new(),
                    mistake: None,
                });
            }
            if is_set_up && ui.button("Remove").clicked() {
                self.forgetting = true;
            }
        });
    }

    fn application(&mut self, ui: &mut Ui, folder: &Path, config: &mut Config) {
        let Some(typed) = &mut self.application else {
            return;
        };
        for step in DISCORD_STEPS {
            ui.add(egui::Label::new(step).wrap());
        }
        ui.add_space(8.0);
        if ui.button("Open Discord's page").clicked() && !system::open_page(DISCORD_PAGE) {
            typed.mistake = Some(format!(
                "The page did not open. Its address is {DISCORD_PAGE}"
            ));
        }
        ui.add_space(8.0);
        field(ui, "Client ID", TextEdit::singleline(&mut typed.id));
        let secret_id = egui::Id::new("discord secret");
        let edit = TextEdit::singleline(&mut typed.secret)
            .id(secret_id)
            .password(true);
        field(ui, "Client Secret", edit);
        note(
            ui,
            if self.has_secret {
                "Leave it empty to keep the one from before. It is kept encrypted."
            } else {
                "It is kept encrypted, for your Windows account only."
            },
        );
        if let Some(words) = &typed.mistake {
            problem(ui, words);
        }
        ui.add_space(8.0);
        let mut done = false;
        ui.horizontal(|ui| {
            if ui.button("Save").clicked() {
                let id = typed.id.trim();
                let secret = typed.secret.trim();
                typed.mistake = application_mistake(id, secret, self.has_secret).map(String::from);
                if typed.mistake.is_none() {
                    let saved = if secret.is_empty() {
                        Ok(())
                    } else {
                        discord::save_secret(folder, secret)
                    };
                    match saved {
                        Ok(()) => {
                            self.has_secret = true;
                            config.discord_id = id.into();
                            config.discord = true;
                            done = true;
                        }
                        Err(error) => {
                            typed.mistake = Some(format!("The secret could not be saved. {error}"));
                        }
                    }
                }
            }
            done |= ui.button("Cancel").clicked();
        });
        ui.separator();
        if done {
            self.application = None;
            // The field remembers what was typed, to undo it.
            TextEditState::default().store(ui.ctx(), secret_id);
        }
    }
}

fn permissions(ui: &mut Ui, config: &mut Config) {
    switch(ui, "Volume, media and microphone", "", &mut config.sound);
    switch(ui, "Lock and screen off", "", &mut config.lock);
    switch(
        ui,
        "Sleep, restart and shut down",
        "Each needs a long press on the phone.",
        &mut config.power,
    );
    switch(
        ui,
        "Claude and Codex",
        "Shows limits and which sessions run. Never what is written in them.",
        &mut config.ai,
    );
}

/// Moves the damaged file out of the way, and never onto an older one.
fn set_aside(folder: &Path) -> std::io::Result<()> {
    let mut to = folder.join("panel.damaged.json");
    for number in 2.. {
        if !to.try_exists()? {
            break;
        }
        to = folder.join(format!("panel.damaged-{number}.json"));
    }
    std::fs::rename(folder.join(FILE), to)
}

fn is_discord_id(id: &str) -> bool {
    (15..=22).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

fn application_mistake(id: &str, secret: &str, has_secret: bool) -> Option<&'static str> {
    if !is_discord_id(id) {
        return Some("The Client ID is a long number, about 19 digits.");
    }
    if secret.is_empty() {
        return (!has_secret).then_some("The secret is missing.");
    }
    let plain = secret.len() <= 200 && secret.bytes().all(|b| b.is_ascii_graphic());
    (!plain).then_some("That is not a secret from Discord. Copy it again.")
}

/// Different from all others, also from those that were removed: a phone may still show one.
fn new_id(shortcuts: &[Shortcut]) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let mut number = now.map_or(0, |time| time.as_micros());
    loop {
        let id = format!("{number:x}");
        if shortcuts.iter().all(|shortcut| shortcut.id != id) {
            return id;
        }
        number += 1;
    }
}

fn shorten(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let start: String = line.chars().take(most - 1).collect();
    format!("{start}…")
}

fn describe(steps: &[Step]) -> String {
    let one = |step: &Step| match step {
        Step::Open(what) => format!("opens {}", shorten(what, 60)),
        Step::Keys(keys) => format!("presses {}", shorten(keys, 60)),
        Step::Text(_) => "types a text".into(),
        Step::Wait(time) => format!("waits {} s", f64::from(*time) / 1000.0),
    };
    match steps {
        [] => "Does nothing yet".into(),
        [step] => {
            let words = one(step);
            words[..1].to_uppercase() + &words[1..]
        }
        [first, ..] => format!("{} steps. First it {}", steps.len(), one(first)),
    }
}

/// Without the spaces that nobody sees.
fn tidy(shortcut: &Shortcut) -> Shortcut {
    let mut tidy = shortcut.clone();
    tidy.name = shorten(&tidy.name, MAX_NAME);
    for step in &mut tidy.steps {
        if let Step::Open(words) | Step::Keys(words) = step {
            *words = words.trim().into();
        }
    }
    tidy
}

/// Why this shortcut cannot be saved.
fn shortcut_mistake(shortcut: &Shortcut) -> Option<String> {
    if shortcut.name.trim().is_empty() {
        return Some("The shortcut needs a name.".into());
    }
    if shortcut.steps.is_empty() {
        return Some("Add at least one step.".into());
    }
    let mut waits = 0;
    for (number, step) in (1..).zip(&shortcut.steps) {
        let wrong = match step {
            Step::Open(words) => open_mistake(words),
            Step::Keys(words) if !parse_keys(words) => {
                Some("has keys that Tether does not know. Write them as Ctrl+Shift+S.")
            }
            Step::Text(text) if text.is_empty() => Some("has no text."),
            Step::Text(text) if text.len() > 4000 => Some("has too much text."),
            Step::Wait(time) => {
                waits += u64::from(*time);
                None
            }
            Step::Keys(_) | Step::Text(_) => None,
        };
        if let Some(wrong) = wrong {
            return Some(format!("Step {number} {wrong}"));
        }
    }
    (waits > MAX_WAIT.into()).then(|| "All waits together can be 30 s at most.".into())
}

/// The usual mistakes. The panel itself is stricter when the shortcut runs.
fn open_mistake(words: &str) -> Option<&'static str> {
    let words = words.trim();
    let (what, arguments) = match words.strip_prefix('"').map(|rest| rest.split_once('"')) {
        None => (words, ""),
        Some(Some(parts)) => parts,
        Some(None) => return Some("has a quote that does not end."),
    };
    let what = what.trim();
    if what.is_empty() {
        return Some("opens nothing yet.");
    }
    if !arguments.is_empty() && !arguments.starts_with(' ') {
        return Some("needs a space after the program in quotes.");
    }
    let is_drive =
        matches!(what.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic());
    if is_drive || what.starts_with(r"\\") {
        return None;
    }
    let start = what.to_ascii_lowercase();
    let page = ["http://", "https://"]
        .iter()
        .any(|s| start.len() > s.len() && start.starts_with(s));
    if page {
        return (!arguments.is_empty()).then_some("cannot give arguments to a web page.");
    }
    if what.contains(':') {
        return Some("needs a full path, or a page that starts with https://.");
    }
    what.contains(['\\', '/'])
        .then_some("needs the full path, or https:// before a web page.")
}

enum Ending {
    None,
    Save,
    Cancel,
    Remove,
}

/// What the user wants to do with a step.
enum Change {
    Up,
    Down,
    Remove,
    Choose,
}

impl Editing {
    fn new(index: Option<usize>, shortcut: Shortcut) -> Self {
        Self {
            index,
            shortcut,
            mistake: None,
            removing: false,
            choosing: None,
            just_opened: true,
        }
    }

    fn show(&mut self, ui: &mut Ui) -> Ending {
        if std::mem::take(&mut self.just_opened) {
            ui.scroll_to_cursor(Some(Align::TOP));
        }
        self.take_choice();
        let name = if self.index.is_some() {
            "Change a shortcut"
        } else {
            "Add a shortcut"
        };
        section(
            ui,
            name,
            "The phone shows its name and picture. The steps stay here.",
        );
        let edit = TextEdit::singleline(&mut self.shortcut.name).char_limit(MAX_NAME);
        field(ui, "Name", edit);
        ui.add_space(8.0);
        ui.label(strong("Picture"));
        icons(ui, &mut self.shortcut.icon);
        ui.add_space(16.0);
        ui.label(strong("Steps"));
        note(ui, "They run one after another, for 30 s at most.");
        self.steps(ui);
        if let Some(words) = &self.mistake {
            problem(ui, words);
        }
        ui.add_space(16.0);
        self.end(ui)
    }

    /// Puts the chosen file into its step.
    fn take_choice(&mut self) {
        let Some((index, answer)) = &self.choosing else {
            return;
        };
        let answer = match answer.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
            Ok(answer) => answer,
        };
        if let (Some(path), Some(Step::Open(words))) = (answer, self.shortcut.steps.get_mut(*index))
        {
            *words = path;
        }
        self.choosing = None;
    }

    fn steps(&mut self, ui: &mut Ui) {
        let count = self.shortcut.steps.len();
        let is_choosing = self.choosing.is_some();
        let mut change = None;
        for (index, step) in self.shortcut.steps.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                if let Some(what) = step_field(ui, index, count, is_choosing, step) {
                    change = Some((index, what));
                }
            });
        }
        match change {
            Some((index, Change::Up)) => self.shortcut.steps.swap(index - 1, index),
            Some((index, Change::Down)) => self.shortcut.steps.swap(index, index + 1),
            Some((index, Change::Remove)) => {
                self.shortcut.steps.remove(index);
            }
            Some((index, Change::Choose)) => {
                self.choosing = Some((index, choose_file(ui.ctx())));
            }
            None => {}
        }
        if count >= MAX_STEPS {
            note(ui, "There is no room for more steps.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Add a step:");
            for (words, name, step) in [
                (
                    "Open",
                    "Add a step that opens something",
                    Step::Open(String::new()),
                ),
                (
                    "Keys",
                    "Add a step that presses keys",
                    Step::Keys(String::new()),
                ),
                (
                    "Text",
                    "Add a step that types a text",
                    Step::Text(String::new()),
                ),
                ("Wait", "Add a step that waits", Step::Wait(1000)),
            ] {
                if named(ui, !is_choosing, words, name).clicked() {
                    self.shortcut.steps.push(step);
                }
            }
        });
    }

    fn end(&mut self, ui: &mut Ui) -> Ending {
        let mut ending = Ending::None;
        ui.horizontal(|ui| {
            if self.removing {
                let really = RichText::new("Remove it").color(palette(ui).problem);
                if ui.button(really).clicked() {
                    ending = Ending::Remove;
                }
                if ui.button("Keep").clicked() {
                    self.removing = false;
                }
                return;
            }
            if main_button(ui, "Save").clicked() {
                self.mistake = shortcut_mistake(&self.shortcut);
                if self.mistake.is_none() {
                    ending = Ending::Save;
                }
            }
            if ui.button("Cancel").clicked() {
                ending = Ending::Cancel;
            }
            if self.index.is_some() && ui.button("Remove shortcut").clicked() {
                self.removing = true;
            }
        });
        ending
    }
}

fn step_field(
    ui: &mut Ui,
    index: usize,
    count: usize,
    is_choosing: bool,
    step: &mut Step,
) -> Option<Change> {
    let number = index + 1;
    let (title, hint) = match step {
        Step::Open(_) => (
            "Open",
            r#"A program, file, folder or web page. With arguments: "C:\App\app.exe" -new"#,
        ),
        Step::Keys(_) => (
            "Press keys",
            "Such as Ctrl+Shift+S, Win+D, F5 or Play Pause.",
        ),
        Step::Text(_) => (
            "Type a text",
            "Anyone who can open this page can read it here.",
        ),
        Step::Wait(_) => ("Wait", "Gives a program time to open."),
    };
    let title = format!("{number}. {title}");
    let mut change = None;
    step_head(ui, &title, hint, |ui| {
        let of = |what: &str| format!("{what} step {number}");
        // While a file is chosen, its step must stay in its place.
        if named(ui, !is_choosing, "Remove", &of("Remove")).clicked() {
            change = Some(Change::Remove);
        }
        let last = number == count;
        if named(
            ui,
            !last && !is_choosing,
            "↓",
            &format!("{} down", of("Move")),
        )
        .clicked()
        {
            change = Some(Change::Down);
        }
        if named(
            ui,
            index > 0 && !is_choosing,
            "↑",
            &format!("{} up", of("Move")),
        )
        .clicked()
        {
            change = Some(Change::Up);
        }
    });
    match step {
        Step::Open(words) => {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let name = format!("Choose the file for step {number}");
                    if named(ui, !is_choosing, "Choose file", &name).clicked() {
                        change = Some(Change::Choose);
                    }
                    let edit = TextEdit::singleline(words).interactive(!is_choosing);
                    named_edit(ui, &title, edit);
                });
            });
        }
        Step::Keys(words) => {
            named_edit(ui, &title, TextEdit::singleline(words));
            if !words.trim().is_empty() && !parse_keys(words) {
                note(ui, "Tether does not know these keys.");
            }
        }
        Step::Text(text) => {
            named_edit(ui, &title, TextEdit::multiline(text).desired_rows(2));
        }
        Step::Wait(time) => {
            let value = DragValue::from_get_set(|new| {
                if let Some(seconds) = new {
                    *time = (seconds * 1000.0).round().clamp(0.0, MAX_WAIT.into()) as u32;
                }
                f64::from(*time) / 1000.0
            });
            let value = value
                .range(0.1..=30.0)
                .speed(0.05)
                .max_decimals(1)
                .suffix(" s");
            let response = ui.add_sized(vec2(110.0, 44.0), value);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Seconds to wait")
            });
        }
    }
    ui.add_space(4.0);
    ui.separator();
    change
}

/// Like a row, but its field comes before the line.
fn step_head(ui: &mut Ui, title: &str, hint: &str, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.set_width((ui.available_width() - 250.0).max(120.0));
            ui.add_space(5.0);
            ui.label(strong(title));
            note(ui, hint);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), controls);
    });
}

/// A button whose words alone would not tell a blind user what it belongs to.
fn named(ui: &mut Ui, enabled: bool, words: &str, name: &str) -> Response {
    let response = ui.add_enabled(enabled, Button::new(words).min_size(vec2(44.0, 44.0)));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    response
}

fn named_edit(ui: &mut Ui, name: &str, edit: TextEdit) -> Response {
    ui.scope(|ui| {
        let radius = CornerRadius::same(10);
        let widgets = &mut ui.visuals_mut().widgets;
        for widget in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            widget.corner_radius = radius;
        }
        let width = ui.available_width();
        let edit = edit.desired_width(width).margin(Margin::symmetric(14, 10));
        let response = ui.add(edit);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, name));
        response
    })
    .inner
}

/// A text field below its name.
fn field(ui: &mut Ui, name: &str, edit: TextEdit) {
    ui.label(strong(name));
    named_edit(ui, name, edit);
}

/// A shortcut in the list: its picture, its name, what it does, and buttons.
fn listed(ui: &mut Ui, shortcut: &Shortcut, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(54.0);
        let palette = palette(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
        ui.painter().rect_filled(rect, 12.0, palette.soft);
        draw_icon(
            ui.painter(),
            rect.shrink(10.0),
            &shortcut.icon,
            palette.text,
        );
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.set_width((ui.available_width() - 250.0).max(120.0));
            ui.add_space(5.0);
            ui.label(strong(shortcut.name.as_str()));
            note(ui, describe(&shortcut.steps));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), controls);
    });
    ui.separator();
}

/// All pictures, of which one is chosen.
fn icons(ui: &mut Ui, chosen: &mut String) {
    let palette = palette(ui);
    ui.horizontal_wrapped(|ui| {
        // All of them fit on one line.
        ui.spacing_mut().item_spacing.x = 6.0;
        for name in ICONS {
            let is_chosen = chosen == name;
            let (rect, response) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
            response.widget_info(|| {
                let kind = egui::WidgetType::RadioButton;
                egui::WidgetInfo::selected(kind, true, is_chosen, icon_word(name))
            });
            let (ground, color) = if is_chosen {
                (palette.accent, palette.on_accent)
            } else if response.hovered() {
                (palette.soft.lerp_to_gamma(palette.text, 0.1), palette.text)
            } else {
                (palette.soft, palette.text)
            };
            ui.painter().rect_filled(rect, 12.0, ground);
            draw_icon(ui.painter(), rect.shrink(10.0), name, color);
            if response.has_focus() {
                let edge = Stroke::new(2.0, palette.text);
                let around = rect.expand(3.0);
                ui.painter()
                    .rect_stroke(around, 15.0, edge, StrokeKind::Inside);
            }
            if response.on_hover_text(icon_word(name)).clicked() {
                *chosen = name.into();
            }
        }
    });
}

fn icon_word(name: &str) -> &'static str {
    match name {
        "code" => "Code",
        "web" => "Web",
        "folder" => "Folder",
        "shot" => "Screenshot",
        "cup" => "Break",
        "mic" => "Microphone",
        "play" => "Play",
        "game" => "Game",
        "mail" => "Mail",
        "file" => "File",
        "gear" => "Settings",
        _ => "Star",
    }
}

/// A part of a picture, on a field of 24 by 24.
enum Mark {
    Line(&'static [(f32, f32)]),
    Loop(&'static [(f32, f32)]),
    Circle(f32, f32, f32),
}

#[rustfmt::skip]
fn marks(icon: &str) -> &'static [Mark] {
    use Mark::{Circle, Line, Loop};
    match icon {
        "code" => &[
            Line(&[(8., 7.), (3., 12.), (8., 17.)]),
            Line(&[(16., 7.), (21., 12.), (16., 17.)]),
            Line(&[(14., 4.), (10., 20.)]),
        ],
        "web" => &[
            Circle(12., 12., 9.),
            Line(&[(3., 12.), (21., 12.)]),
            Loop(&[
                (12., 3.), (14.6, 6.5), (15.7, 10.), (15.7, 14.), (14.6, 17.5), (12., 21.),
                (9.4, 17.5), (8.3, 14.), (8.3, 10.), (9.4, 6.5),
            ]),
        ],
        "folder" => &[
            Loop(&[(3., 6.), (9., 6.), (11., 8.), (21., 8.), (21., 19.), (3., 19.)]),
        ],
        "shot" => &[
            Line(&[(4., 8.), (4., 4.), (8., 4.)]),
            Line(&[(16., 4.), (20., 4.), (20., 8.)]),
            Line(&[(20., 16.), (20., 20.), (16., 20.)]),
            Line(&[(8., 20.), (4., 20.), (4., 16.)]),
            Loop(&[(9., 9.), (15., 9.), (15., 15.), (9., 15.)]),
        ],
        "cup" => &[
            Loop(&[
                (5., 8.), (16., 8.), (16., 14.), (14.5, 17.5), (11., 19.), (10., 19.),
                (6.5, 17.5), (5., 14.),
            ]),
            Line(&[(16., 9.), (18., 9.), (20., 10.), (20.5, 11.5), (20., 13.), (18., 14.), (16., 14.)]),
            Line(&[(8., 3.), (8., 5.)]),
            Line(&[(12., 3.), (12., 5.)]),
        ],
        "mic" => &[
            Loop(&[
                (9., 6.), (9.9, 3.9), (12., 3.), (14.1, 3.9), (15., 6.), (15., 11.),
                (14.1, 13.1), (12., 14.), (9.9, 13.1), (9., 11.),
            ]),
            Line(&[(6., 11.), (6.8, 14.), (9., 16.2), (12., 17.), (15., 16.2), (17.2, 14.), (18., 11.)]),
            Line(&[(12., 17.), (12., 21.)]),
        ],
        "play" => &[Loop(&[(8., 5.5), (19., 12.), (8., 18.5)])],
        "game" => &[
            Loop(&[
                (7., 7.), (17., 7.), (20., 10.), (21.5, 16.5), (18.5, 18.), (15., 14.5),
                (9., 14.5), (5.5, 18.), (2.5, 16.5), (4., 10.),
            ]),
            Line(&[(6.7, 10.8), (10.3, 10.8)]),
            Line(&[(8.5, 9.), (8.5, 12.6)]),
            Circle(16., 10.8, 0.8),
        ],
        "mail" => &[
            Loop(&[(3., 6.), (21., 6.), (21., 18.), (3., 18.)]),
            Line(&[(3., 7.), (12., 13.), (21., 7.)]),
        ],
        "file" => &[
            Loop(&[(6., 3.), (14., 3.), (19., 8.), (19., 21.), (6., 21.)]),
            Line(&[(14., 3.), (14., 8.), (19., 8.)]),
        ],
        "gear" => &[
            Circle(12., 12., 2.8),
            Circle(12., 12., 6.5),
            Line(&[(12., 5.5), (12., 2.8)]),
            Line(&[(12., 18.5), (12., 21.2)]),
            Line(&[(5.5, 12.), (2.8, 12.)]),
            Line(&[(18.5, 12.), (21.2, 12.)]),
            Line(&[(7.4, 7.4), (5.5, 5.5)]),
            Line(&[(16.6, 16.6), (18.5, 18.5)]),
            Line(&[(7.4, 16.6), (5.5, 18.5)]),
            Line(&[(16.6, 7.4), (18.5, 5.5)]),
        ],
        _ => &[
            Loop(&[
                (12., 3.), (14.7, 9.), (21., 9.6), (16.2, 13.8), (17.7, 20.2), (12., 16.8),
                (6.3, 20.2), (7.8, 13.8), (3., 9.6), (9.3, 9.),
            ]),
        ],
    }
}

fn draw_icon(painter: &Painter, rect: Rect, icon: &str, color: Color32) {
    let scale = rect.width() / 24.0;
    let at = |&(x, y): &(f32, f32)| -> Pos2 { rect.min + vec2(x, y) * scale };
    let stroke = Stroke::new(1.8 * scale, color);
    for mark in marks(icon) {
        painter.add(match mark {
            Mark::Line(points) => Shape::line(points.iter().map(at).collect(), stroke),
            Mark::Loop(points) => Shape::closed_line(points.iter().map(at).collect(), stroke),
            Mark::Circle(x, y, radius) => {
                Shape::circle_stroke(at(&(*x, *y)), radius * scale, stroke)
            }
        });
    }
}

/// Asks for a file on a thread of its own, so that this window goes on being drawn behind.
fn choose_file(context: &egui::Context) -> Receiver<Option<String>> {
    let (tell, answer) = channel();
    let context = context.clone();
    // SAFETY: a plain call. It tells the window of this thread that is in front.
    let owner = unsafe { GetActiveWindow() }.0 as isize;
    std::thread::spawn(move || {
        // SAFETY: COM is given back on the same thread, after everything that needs it is gone.
        let path = unsafe {
            let started =
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
            let path = ask_for_file(HWND(owner as _));
            if started {
                CoUninitialize();
            }
            path
        };
        // An error is also what "Cancel" gives.
        let _ = tell.send(path.ok());
        context.request_repaint();
    });
    answer
}

/// # Safety
///
/// COM must be ready on this thread.
unsafe fn ask_for_file(owner: HWND) -> windows::core::Result<String> {
    // SAFETY: the caller has started COM. The text is ours, and is given back once.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        // A link from the Start menu stays a link, with the arguments that it holds.
        let options = FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_NODEREFERENCELINKS;
        dialog.SetOptions(dialog.GetOptions()? | options)?;
        dialog.Show((!owner.is_invalid()).then_some(owner))?;
        let text = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(path?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput};
    use std::path::PathBuf;

    fn shortcut(steps: Vec<Step>) -> Shortcut {
        Shortcut {
            id: "a".into(),
            name: "Work".into(),
            icon: "star".into(),
            steps,
        }
    }

    #[test]
    fn a_shortcut_says_what_it_does() {
        let open = Step::Open(r"D:\Projects".into());
        assert_eq!(describe(&[]), "Does nothing yet");
        assert_eq!(describe(std::slice::from_ref(&open)), r"Opens D:\Projects");
        assert_eq!(describe(&[Step::Wait(1500)]), "Waits 1.5 s");
        // What it types may be private.
        assert_eq!(describe(&[Step::Text("hello".into())]), "Types a text");
        let two = [open, Step::Keys("F5".into())];
        assert_eq!(describe(&two), r"2 steps. First it opens D:\Projects");
        assert_eq!(shorten(&"ä".repeat(90), 60).chars().count(), 60);
    }

    #[test]
    fn mistakes_are_found_before_saving() {
        let fine = [
            Step::Open(r#""C:\a b\x.exe" -n"#.into()),
            Step::Open("notepad".into()),
            Step::Open("https://example.com".into()),
            Step::Open(r"D:\Projects".into()),
            Step::Text("a".into()),
            Step::Wait(MAX_WAIT),
        ];
        assert_eq!(shortcut_mistake(&shortcut(fine.to_vec())), None);
        for steps in [
            vec![],
            vec![Step::Open(" ".into())],
            vec![Step::Open("\"C:\\x.exe".into())],
            vec![Step::Open("example.com/a".into())],
            vec![Step::Open("shell:startup".into())],
            vec![Step::Open("https://".into())],
            vec![Step::Keys("nonsense".into())],
            vec![Step::Text(String::new())],
            vec![Step::Wait(MAX_WAIT), Step::Wait(1)],
        ] {
            assert!(
                shortcut_mistake(&shortcut(steps.clone())).is_some(),
                "{steps:?}"
            );
        }
        let mut nameless = shortcut(fine.to_vec());
        nameless.name = "  ".into();
        assert!(shortcut_mistake(&nameless).is_some());
    }

    #[test]
    fn discords_numbers_and_secrets_are_checked() {
        let id = "1234567890123456789";
        assert_eq!(application_mistake(id, "abc-DEF_1", false), None);
        assert_eq!(application_mistake(id, "", true), None);
        assert!(application_mistake(id, "", false).is_some());
        assert!(application_mistake("12345", "abc", false).is_some());
        assert!(application_mistake("123456789012345678a", "abc", false).is_some());
        assert!(application_mistake(id, "abc def", false).is_some());
    }

    #[test]
    fn a_new_shortcut_gets_an_id_of_its_own() {
        let mut all = Vec::new();
        for _ in 0..50 {
            let id = new_id(&all);
            assert!(all.iter().all(|s: &Shortcut| s.id != id));
            all.push(Shortcut {
                id,
                ..Shortcut::default()
            });
        }
    }

    #[test]
    fn each_picture_is_drawn_and_named() {
        let star = icon_word("star");
        for name in &ICONS[1..] {
            assert_ne!(icon_word(name), star);
            assert!(!std::ptr::eq(marks(name), marks("star")));
        }
        for name in ICONS {
            for mark in marks(name) {
                let points: &[(f32, f32)] = match mark {
                    Mark::Line(points) | Mark::Loop(points) => points,
                    Mark::Circle(..) => &[],
                };
                let inside = |v: f32| (2.0..=22.0).contains(&v);
                assert!(
                    points.iter().all(|(x, y)| inside(*x) && inside(*y)),
                    "{name}"
                );
            }
        }
    }

    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let name = format!("tether-page-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Draws the page as the window does, and returns the words on it.
    fn draw(
        context: &egui::Context,
        draft: &mut Draft,
        folder: &Path,
        events: Vec<Event>,
    ) -> Vec<(String, Pos2)> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 2400.0))),
            events,
            ..Default::default()
        };
        let output = context.run_ui(input, |ui| {
            if !draft.edit(ui, folder) {
                draft.page(ui, folder);
            }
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

    struct Window {
        context: egui::Context,
        draft: Draft,
        place: Place,
    }

    impl Window {
        fn new(name: &str) -> Self {
            let context = egui::Context::default();
            theme::apply(&context);
            Self {
                context,
                draft: Draft::default(),
                place: Place::new(name),
            }
        }

        fn draw(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
            draw(&self.context, &mut self.draft, &self.place.0, events)
        }

        fn click(&mut self, words: &str) {
            self.draw(vec![]);
            let texts = self.draw(vec![]);
            let found = texts.iter().rev().find(|(text, _)| text == words);
            let at = found.unwrap_or_else(|| panic!("no {words} in {texts:?}")).1;
            self.draw(vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                self.draw(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }

        fn shows(&mut self, words: &str) -> bool {
            self.draw(vec![])
                .iter()
                .any(|(text, _)| text.contains(words))
        }

        fn saved(&self) -> Config {
            Config::load(&self.place.0).unwrap()
        }
    }

    #[test]
    fn shortcuts_are_added_moved_and_removed() {
        let mut window = Window::new("shortcuts");
        window.click("Add a shortcut");
        window.click("Save");
        assert!(window.shows("needs a name"));
        window.draft.editing.as_mut().unwrap().shortcut.name = " One ".into();
        window.click("Wait");
        window.click("Save");
        assert_eq!(window.saved().shortcuts[0].name, "One");
        assert_eq!(window.saved().shortcuts[0].steps, [Step::Wait(1000)]);

        window.click("Add a shortcut");
        window.draft.editing.as_mut().unwrap().shortcut.name = "Two".into();
        window.click("Keys");
        window.click("Save");
        assert!(window.shows("Step 1 has keys"));
        let editing = window.draft.editing.as_mut().unwrap();
        editing.shortcut.steps[0] = Step::Keys("F5".into());
        window.click("Save");
        // The last "↑" on the page belongs to the second one.
        window.click("↑");
        let names = |window: &Window| {
            let all = window.saved().shortcuts;
            all.into_iter().map(|s| s.name).collect::<Vec<_>>()
        };
        assert_eq!(names(&window), ["Two", "One"]);

        window.click("Change");
        window.click("Remove shortcut");
        assert_eq!(names(&window).len(), 2);
        window.click("Remove it");
        assert_eq!(names(&window), ["Two"]);
    }

    #[test]
    fn a_damaged_file_stays_until_the_user_decides() {
        let mut window = Window::new("damaged");
        let file = window.place.0.join(FILE);
        std::fs::write(&file, "{ my shortcuts").unwrap();
        assert!(window.shows("cannot be read"));
        window.click("Try again");
        assert!(window.shows("cannot be read"));
        window.click("Start over");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ my shortcuts");
        window.click("Start over");
        assert!(window.shows("Add a shortcut"));
        assert!(!file.exists());
        let kept = window.place.0.join("panel.damaged.json");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "{ my shortcuts");
    }

    #[test]
    fn a_change_that_cannot_be_saved_is_told() {
        let mut window = Window::new("unsaved");
        window.shows("");
        std::fs::remove_dir_all(&window.place.0).unwrap();
        window.click("Add a shortcut");
        window.draft.editing.as_mut().unwrap().shortcut.name = "One".into();
        window.click("Wait");
        window.click("Save");
        assert!(window.shows("could not be saved"));
        assert!(window.draft.editing.is_some());
    }

    #[test]
    fn a_typed_secret_does_not_stay_in_memory_of_the_page() {
        let mut window = Window::new("secret");
        window.click("Set up");
        assert!(window.shows("New Application"));
        window.draft.application.as_mut().unwrap().secret = "topsecret".into();
        assert!(!window.shows("topsecret"));
        window.click("Cancel");
        assert!(window.draft.application.is_none());
        assert_eq!(window.saved(), Config::default());
    }
}
