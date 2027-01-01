//! Everything the window does that can take time. It works in the background and leaves its
//! results in [`State`], which the window draws.

mod away;
pub mod browsers;
mod mouse_link;
pub mod reach;
pub mod why;

use crate::deck::{Rights, User};
use crate::mice::{self, Mice};
use crate::settings::{Purpose, Right, Settings};
use crate::share::{self, Notice};
use crate::{anywhere, own_name, report, vault};
use away::Away;
use browsers::Browsers;
use mouse::Side;
use net::discovery::{Change, Discovery, Found, Kind};
use net::{Device, DeviceId, Event, Node, PORT, Pin, Store};
use reach::{Changes, Reach};
use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};
use why::Why;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// As long as `Node` accepts it.
const PIN_LIFETIME: Duration = Duration::from_secs(120);
const MONITOR_INTERVAL: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
/// How often to write down that a device is still there.
const SEEN_INTERVAL: Duration = Duration::from_secs(300);
const GOODBYE_LIMIT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct State {
    pub devices: Vec<Device>,
    pub found: Vec<Found>,
    /// Why nobody can view this device, although the user allows it.
    pub share_problem: Option<String>,
    /// Who views this device now.
    pub viewers: Vec<Device>,
    pub code: Option<PairingCode>,
    /// For the QR code with which a phone can bring us the code of another device.
    pub request: Option<String>,
    pub pairing: Pairing,
    pub browsers: Browsers,
    pub viewing: Option<Viewing>,
    pub monitor: Monitor,
    pub gamepad_driver: bool,
    pub reach: Reach,
    pub message: Option<Message>,
    pub away: Away,
    /// With whom this process shares the mouse, or else the agent.
    pub mice: Vec<mice::Shared>,
    pub mouse_at_agent: Option<mice::Shared>,
    /// A device that has just been paired, and an older entry with the same name.
    pub twins: Option<(DeviceId, DeviceId)>,
    pub why: Option<Why>,
    node: Option<Node>,
}

/// What lets one new device pair with this one.
#[derive(Clone)]
pub struct PairingCode {
    pub pin: Pin,
    pub until: Instant,
    /// The same, for a camera.
    pub qr: String,
}

impl PairingCode {
    pub fn is_over(&self) -> bool {
        Instant::now() >= self.until
    }
}

#[derive(Default, PartialEq)]
pub enum Pairing {
    #[default]
    Idle,
    Busy,
    Failed(String),
    Done(String),
}

/// What the viewer reads from its input.
pub const PAUSE: &str = "pause";
pub const RESUME: &str = "resume";
/// Its addresses follow, separated by commas.
pub const MOVED: &str = "at ";

pub struct Viewing {
    pub id: DeviceId,
    /// What is going on, or how it is going once `connected`.
    pub status: String,
    pub connected: bool,
    pub second_monitor: bool,
    /// The user works on this device again, and the connection stays.
    pub paused: bool,
    /// The address that it is connected to.
    at: Option<IpAddr>,
    /// The number of its process.
    process: u32,
    /// Where the viewer looks for the device when the connection breaks.
    addresses: Vec<SocketAddr>,
    /// Dropping it asks the viewer to quit.
    input: Option<ChildStdin>,
}

impl Viewing {
    /// Takes in what the viewer says.
    fn hear(&mut self, line: String) {
        if self.input.is_none() {
            return; // It is about to quit.
        }
        if line == viewer::PAUSED || line == viewer::RESUMED {
            self.paused = line == viewer::PAUSED;
            self.status.clear();
            return;
        }
        self.at = away::connected_to(&line).or(self.at);
        let measured = measurements(&line);
        self.connected = measured.is_some() || line.starts_with("Connected");
        self.status = match measured {
            Some(words) => words,
            None if self.connected => String::new(),
            None => line,
        };
    }
}

fn list(addresses: &[SocketAddr]) -> String {
    let texts: Vec<_> = addresses.iter().map(ToString::to_string).collect();
    texts.join(",")
}

/// The two numbers that matter most, if the line has the viewer's measurements.
fn measurements(line: &str) -> Option<String> {
    let (rate, rest) = line.trim_start().split_once(" fps ")?;
    rate.parse::<u32>().ok()?;
    let delay = rest.split_once("delay")?.1.split_whitespace().next()?;
    Some(format!("{delay} ms, {rate} fps"))
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Monitor {
    pub installed: bool,
    /// The driver has one display, but could have one for each viewer.
    pub only_one: bool,
    pub in_use: bool,
    /// The virtual speaker is installed.
    pub speaker: bool,
    /// Windows may be asking the user something.
    pub busy: bool,
}

#[derive(Clone, PartialEq)]
pub struct Message {
    pub text: String,
    pub is_error: bool,
}

pub struct Backend {
    runtime: Runtime,
    shared: Arc<Shared>,
}

struct Shared {
    context: eframe::egui::Context,
    folder: PathBuf,
    settings: Mutex<Settings>,
    state: Mutex<State>,
    /// The user allowed or forbade connections.
    share_changed: Notify,
    browsers_changed: Notify,
    /// The user is about to need fresh news from Tailscale.
    ask_tailscale: Notify,
    ask_network: Notify,
    second: host::second::SecondMonitor,
    dismiss: host::Dismiss,
    /// A viewer could not see the lock screen here.
    shut_out: Arc<AtomicBool>,
    mice: Arc<Mice>,
    /// The user has stopped sharing the mouse, so it must not start by itself.
    mouse_is_over: Mutex<BTreeSet<DeviceId>>,
    changes: Changes,
    installed_copy: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Backend {
    pub fn start(context: eframe::egui::Context, folder: PathBuf) -> crate::Result<Self> {
        let store = Store::open(&folder)?;
        let state = State {
            devices: store.devices()?,
            ..State::default()
        };
        let settings = Settings::load(&folder)?;
        let shared = Arc::new_cyclic(|shared: &Weak<Shared>| Shared {
            mice: Mice::new(
                {
                    let shared = shared.clone();
                    move |news| {
                        if let Some(shared) = shared.upgrade() {
                            shared.hear_of_mouse(news);
                        }
                    }
                },
                None,
            ),
            mouse_is_over: Mutex::default(),
            context,
            settings: Mutex::new(settings),
            folder,
            state: Mutex::new(state),
            share_changed: Notify::new(),
            browsers_changed: Notify::new(),
            ask_tailscale: Notify::new(),
            ask_network: Notify::new(),
            second: Default::default(),
            dismiss: Default::default(),
            shut_out: Arc::default(),
            changes: Changes::default(),
            installed_copy: reach::is_installed_copy(),
        });
        shared.log(concat!("Tether ", env!("CARGO_PKG_VERSION"), " started"));
        let runtime = Runtime::new()?;
        runtime.spawn(shared.clone().stay_online());
        runtime.spawn(shared.clone().serve_browsers());
        runtime.spawn(shared.clone().watch_monitor());
        runtime.spawn(shared.clone().watch_presence());
        runtime.spawn(shared.clone().watch_tailscale());
        runtime.spawn(shared.clone().share_mouse_by_itself());
        Ok(Self { runtime, shared })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.shared.state)
    }

    pub fn folder(&self) -> &std::path::Path {
        &self.shared.folder
    }

    pub fn settings(&self) -> Settings {
        lock(&self.shared.settings).clone()
    }

    pub fn change_settings(&self, mut new: Settings) {
        // Before the lock, so that an older answer of the agent cannot undo this.
        let _change = self.shared.changes.begin();
        let old = {
            let mut settings = lock(&self.shared.settings);
            new.keep_devices_of(&settings);
            std::mem::replace(&mut *settings, new.clone())
        };
        self.shared.save(&new);
        // What a device has lost must not go on until its session ends by itself.
        {
            let state = self.state();
            let browsers = state.browsers.viewers.iter().copied();
            for id in state.viewers.iter().map(|d| d.id).chain(browsers) {
                if new.takes_from(&old, id) {
                    self.shared.dismiss.ask(Some(id));
                }
            }
        }
        for mouse in self.shared.mice.all() {
            if new.takes_from(&old, mouse.id) {
                self.shared.mice.stop(Some(mouse.id));
            }
        }
        if old.browsers != new.browsers {
            self.shared.browsers_changed.notify_one();
            if new.browsers && !crate::install::browsers_are_let_in() {
                self.let_browsers_in();
            }
        }
        if old.share_text() != new.share_text() && self.tell_agent() {
            return;
        }
        if old.share != new.share {
            self.shared.share_changed.notify_one();
        }
    }

    pub fn show_pin(&self) {
        if self.show_agent_pin() {
            return;
        }
        let mut state = self.state();
        let Some(node) = &state.node else { return };
        let code = node
            .show_pin()
            .and_then(|pin| Ok((pin.clone(), node.offer(pin)?.text())));
        match code {
            Ok((pin, qr)) => {
                let until = Instant::now() + PIN_LIFETIME;
                state.code = Some(PairingCode { pin, until, qr });
                state.message = None;
            }
            Err(error) => state.fail(error),
        }
    }

    pub fn hide_pin(&self) {
        self.state().hide_pin();
    }

    /// Waits for a phone that hands us the code of another device, or no longer.
    pub fn show_request(&self, on: bool) {
        let mut state = self.state();
        let Some(node) = &state.node else { return };
        if on {
            state.request = node.show_request().ok().map(|request| request.text());
        } else {
            node.hide_request();
            state.request = None;
        }
    }

    /// Asks the network again which devices are there.
    pub fn look_for_devices(&self) {
        self.shared.ask_network.notify_one();
    }

    pub fn pair(&self, target: Target, pin: Pin) {
        let (addresses, id, kind) = match target {
            Target::Found(found) => (found.addresses, Some(found.device.id), found.kind),
            Target::Address(ip) => (vec![SocketAddr::from((ip, PORT))], None, None),
        };
        let pairing = self.shared.clone().pair(addresses, id, kind, pin);
        self.runtime.spawn(pairing);
    }

    pub fn rename(&self, device: &Device, name: &str) {
        let mut settings = lock(&self.shared.settings);
        settings.rename(device, name);
        self.shared.save(&settings);
    }

    pub fn choose(&self, purpose: Purpose) {
        let mut settings = lock(&self.shared.settings);
        settings.purpose = purpose;
        self.shared.save(&settings);
    }

    /// Remembers where this device stands, seen from the other one.
    pub fn place(&self, id: DeviceId, side: Side) {
        let shared = self.shared.mice.all();
        let mut settings = lock(&self.shared.settings);
        let before = settings.side(id);
        let mut moved = vec![(id, side)];
        // Whoever stands there changes places with it.
        let there = shared.iter().map(|other| other.id);
        moved.extend(
            there
                .filter(|&other| other != id && settings.side(other) == side)
                .map(|other| (other, before)),
        );
        for (id, side) in &moved {
            settings.sides.insert(id.to_string(), *side);
        }
        self.shared.save(&settings);
        drop(settings);
        for (id, side) in moved {
            let place = mouse::Request::Place(side);
            self.shared.mice.ask(Some(id), place);
        }
    }

    /// Asks the viewer to give this device back to the user for a while, or to go on. It says when
    /// it has done so.
    pub fn pause_viewing(&self, paused: bool) {
        use std::io::Write;
        if let Some(viewing) = &mut self.state().viewing
            && let Some(input) = &mut viewing.input
        {
            crate::system::let_come_to_front(viewing.process);
            let word = if paused { PAUSE } else { RESUME };
            // If it is gone, that is about to be noticed anyway.
            let _ = writeln!(input, "{word}");
        }
    }

    /// The new entry takes the place of the old one, and its name.
    pub fn replace(&self, new: DeviceId, old: DeviceId) {
        {
            let mut settings = lock(&self.shared.settings);
            if let Some(name) = settings.names.get(&old.to_string()).cloned() {
                settings.names.insert(new.to_string(), name);
            }
        }
        self.state().twins = None;
        self.forget(old);
    }

    /// Whether a viewer could not see the lock screen here, and the user has not decided yet.
    pub fn was_shut_out(&self) -> bool {
        self.shared.shut_out.load(Ordering::Relaxed)
    }

    pub fn forget_shut_out(&self) {
        self.shared.shut_out.store(false, Ordering::Relaxed);
    }

    /// Ends the session of a device that views this one.
    pub fn dismiss(&self, id: DeviceId) {
        if !self.dismiss_at_agent(id) {
            self.shared.dismiss.ask(Some(id));
        }
    }

    pub fn forget(&self, id: DeviceId) {
        // The agent ends its sessions by itself then.
        self.shared.dismiss.ask(Some(id));
        if !self.forget_at_agent(id) {
            self.shared.forget(id);
        }
    }

    /// Starts the viewer as a process of its own, so that nothing here can disturb it.
    pub fn view(&self, id: DeviceId, second_monitor: bool) {
        if self.state().viewing.is_some() {
            return;
        }
        // Both at once would pull the pointer to and fro. It may come back by itself afterwards.
        self.end_mouse(None);
        let mut settings = self.settings();
        let mut state = self.state();
        state.message = None;
        let device = state.devices.iter().find(|d| d.id == id);
        let addresses = device.map_or(vec![], |device| state.addresses(&settings, device));
        self.shared.ask_tailscale.notify_one();
        if addresses.is_empty() {
            return state.fail("This device was not found on the network.");
        }
        if settings.kinds.get(&id.to_string()) == Some(&Kind::Phone) {
            // It cannot send this, nor change the size of its screen.
            (settings.av1, settings.match_screen) = (false, false);
        }
        let mut options = settings.view_options();
        if second_monitor {
            options.push("--second-monitor".into());
        }
        let started = std::env::current_exe().and_then(|program| {
            Command::new(program)
                .args(["view", "--quit-with-input", "--device", &id.to_string()])
                .args(["--at", &list(&addresses)])
                .args(options)
                .env("TETHER_FOLDER", &self.shared.folder)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .creation_flags(CREATE_NO_WINDOW.0)
                .spawn()
        });
        let mut child = match started {
            Ok(child) => child,
            Err(error) => return state.fail(error),
        };
        state.viewing = Some(Viewing {
            id,
            status: "Connecting".into(),
            connected: false,
            second_monitor,
            paused: false,
            at: None,
            process: child.id(),
            addresses,
            input: child.stdin.take(),
        });
        let (Some(output), Some(errors)) = (child.stdout.take(), child.stderr.take()) else {
            return;
        };
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            shared.read_status(output);
        });
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let error = last_error(errors);
            let failed = child.wait().is_ok_and(|status| !status.success());
            shared.update(|state| {
                state.viewing = None;
                if failed {
                    state.away.awake.retain(|&awake| awake != id);
                    let error = error.unwrap_or_else(|| "the viewer stopped unexpectedly".into());
                    state.fail(format!("Not connected: {error}."));
                }
            });
        });
    }

    pub fn stop_viewing(&self) {
        if let Some(viewing) = &mut self.state().viewing {
            viewing.status = "Disconnecting".into();
            viewing.connected = false;
            viewing.input = None;
        }
    }

    pub fn remove_monitor(&self) {
        self.monitor_work("Removed the second monitor.", || {
            Ok(monitor::remove().map(|_| ())?)
        });
    }

    pub fn install_driver(&self) {
        self.monitor_work("Installed the display driver.", || {
            Ok(host::second::install(crate::USUAL_MODE)?)
        });
    }

    pub fn install_speaker(&self) {
        self.monitor_work("Installed the virtual speaker.", host::speaker::install);
    }

    /// The user installs that driver, not Tether.
    pub fn open_gamepad_page(&self) {
        if !crate::system::open_page(input::gamepad::DRIVER_PAGE) {
            let page = input::gamepad::DRIVER_PAGE;
            self.state().fail(format!("Could not open {page}."));
        }
    }

    /// Writes a report to the desktop.
    pub fn save_report(&self) {
        let shared = self.shared.clone();
        self.runtime.spawn_blocking(move || {
            let settings = lock(&shared.settings).clone();
            let saved = report::save(&shared.folder, &settings).map_err(|error| error.to_string());
            shared.update(|state| match saved {
                Ok(path) => {
                    let name = path.file_name().unwrap_or_default().display();
                    state.tell(format!("\"{name}\" is on your desktop."));
                }
                Err(error) => state.fail(format!("The report was not saved: {error}.")),
            });
        });
    }

    /// Lets several devices have a second monitor here at once.
    pub fn prepare_driver(&self) {
        self.monitor_work(
            "Several devices can have a second monitor here now.",
            || match host::second::prepare()? {
                monitor::Several::Yes(_) => Ok(()),
                _ => Err("The driver still has one display. Restarting Windows may help.".into()),
            },
        );
    }

    pub fn uninstall_driver(&self) {
        self.monitor_work("Removed the display driver.", || {
            Ok(host::second::uninstall()?)
        });
    }

    fn monitor_work(
        &self,
        done: &'static str,
        work: impl FnOnce() -> crate::Result<()> + Send + 'static,
    ) {
        let mut state = self.state();
        if std::mem::replace(&mut state.monitor.busy, true) {
            return;
        }
        state.message = None;
        let shared = self.shared.clone();
        self.runtime.spawn_blocking(move || {
            // The error type cannot cross threads, but its text can.
            let result = work().map_err(|error| error.to_string());
            let now = Monitor::look();
            shared.update(|state| {
                state.monitor = now;
                match result {
                    Ok(()) => state.tell(done),
                    Err(error) => state.fail(error),
                }
            });
        });
    }

    /// Says goodbye to the other devices. If the second monitor is in use, its guard removes it
    /// as soon as this process has ended.
    pub fn shut_down(&self) {
        self.shared.mice.stop(None);
        let node = {
            let mut state = self.state();
            state.viewing = None;
            state.node.take()
        };
        if let Some(node) = node {
            self.runtime.block_on(async {
                let _ = timeout(GOODBYE_LIMIT, node.shut_down()).await;
            });
        }
    }
}

pub enum Target {
    Found(Found),
    Address(IpAddr),
}

impl State {
    fn tell(&mut self, text: impl ToString) {
        self.message = Some(Message {
            text: text.to_string(),
            is_error: false,
        });
    }

    pub fn fail(&mut self, error: impl ToString) {
        self.message = Some(Message {
            text: error.to_string(),
            is_error: true,
        });
    }

    fn hide_pin(&mut self) {
        if let Some(node) = &self.node {
            node.hide_pin();
        }
        self.code = None;
    }

    fn read_devices(&mut self) {
        let devices = self.node.as_ref().map(|node| node.store().devices());
        match devices {
            Some(Ok(devices)) => {
                self.look_for_twins(&devices);
                self.devices = devices;
                self.read_wakeable();
            }
            Some(Err(error)) => self.fail(error),
            None => {}
        }
    }

    /// Setting up a phone or a machine again makes it a new device, and the old entry useless.
    fn look_for_twins(&mut self, now: &[Device]) {
        let is_known = |id| self.devices.iter().any(|d| d.id == id);
        let is_there = |id| self.found.iter().any(|f| f.device.id == id);
        for new in now.iter().filter(|d| !is_known(d.id)) {
            let old = self.devices.iter().find(|d| {
                d.name == new.name && !is_there(d.id) && now.iter().any(|n| n.id == d.id)
            });
            if let Some(old) = old {
                self.twins = Some((new.id, old.id));
            }
        }
        let is_left = |id| now.iter().any(|d| d.id == id);
        self.twins = self.twins.filter(|&(a, b)| is_left(a) && is_left(b));
    }

    /// Paired devices that are there now, as far as we know.
    fn present(&self) -> Vec<DeviceId> {
        let viewing = self.viewing.as_ref().filter(|v| v.connected).map(|v| v.id);
        let mut all: Vec<_> = self.found.iter().map(|f| f.device.id).collect();
        all.extend(&self.away.awake);
        all.extend(viewing);
        all.extend(self.viewers.iter().map(|d| d.id));
        all.retain(|&id| self.devices.iter().any(|d| d.id == id));
        all.sort_by_key(ToString::to_string);
        all.dedup();
        all
    }

    fn notice(&mut self, notice: Notice) {
        match notice {
            Notice::Handed(_) => {}
            Notice::Paired(device) => {
                self.code = None;
                self.read_devices();
                self.tell(format!("Paired with {}.", device.name));
            }
            Notice::PairingFailed(error) => {
                // Anyone on the network can send a wrong code, so one does not end it.
                if self.node.as_ref().is_some_and(Node::is_pairing) {
                    self.fail(format!(
                        "Pairing failed: {error}. The code can still be used."
                    ));
                } else {
                    self.code = None;
                    self.fail(format!("Pairing failed: {error}."));
                }
            }
            Notice::Viewing(device, _) => self.viewers.push(device),
            Notice::Left(device, error) => {
                self.viewers.retain(|other| other.id != device.id);
                // Most sessions end with a closed connection. That is no problem.
                if let Some(error) = error
                    && !matches!(error, host::HostError::Net(_))
                {
                    self.fail(format!("{} was disconnected: {error}.", device.name));
                }
            }
        }
    }
}

impl Monitor {
    fn look() -> Self {
        Self {
            installed: monitor::is_installed(),
            only_one: monitor::several() == monitor::Several::No,
            in_use: monitor::is_attached(),
            speaker: audio::speaker::is_installed(),
            busy: false,
        }
    }
}

impl Shared {
    fn update(&self, change: impl FnOnce(&mut State)) {
        let news = {
            let mut state = lock(&self.state);
            let before = state.message.clone();
            change(&mut state);
            state
                .message
                .clone()
                .filter(|now| before.as_ref() != Some(now))
        };
        if let Some(message) = news {
            self.log(&message.text);
        }
        self.context.request_repaint();
    }

    /// For the user's own report. Never what is typed, copied or shown.
    fn log(&self, line: &str) {
        vault::log(&self.folder, line);
    }

    fn save(&self, settings: &Settings) {
        if let Err(error) = settings.save(&self.folder) {
            self.update(|state| state.fail(format!("The settings were not saved: {error}.")));
        }
    }

    fn forget(&self, id: DeviceId) {
        self.mice.stop(Some(id));
        self.update(|state| {
            if let Some(node) = &state.node
                && let Err(error) = node.store().remove(id)
            {
                state.fail(error);
            }
            state.read_devices();
        });
        let mut settings = lock(&self.settings);
        settings.forget(id);
        self.save(&settings);
    }

    /// Keeps the addresses of a paired device for when discovery cannot find it.
    fn remember(&self, id: DeviceId, addresses: Vec<SocketAddr>, kind: Option<Kind>) {
        let mut settings = lock(&self.settings);
        let before = settings.clone();
        settings.addresses.insert(id.to_string(), addresses);
        if let Some(kind) = kind {
            settings.kinds.insert(id.to_string(), kind);
        }
        if *settings != before {
            self.save(&settings);
        }
    }

    /// Writes down when devices came, stayed and left.
    async fn watch_presence(self: Arc<Self>) {
        let mut before = Vec::new();
        let mut written = Instant::now();
        loop {
            let now = lock(&self.state).present();
            let is_due = written.elapsed() >= SEEN_INTERVAL && !now.is_empty();
            if now != before || is_due {
                let left: Vec<_> = {
                    let state = lock(&self.state);
                    let left = before.iter().filter(|id| !now.contains(id));
                    // One that has just been removed must not come back into the settings.
                    left.filter(|&&id| state.devices.iter().any(|d| d.id == id))
                        .copied()
                        .collect()
                };
                let time = unix_time();
                let mut settings = lock(&self.settings);
                for id in now.iter().chain(&left) {
                    settings.seen.insert(id.to_string(), time);
                }
                self.save(&settings);
                drop(settings);
                self.context.request_repaint();
                written = Instant::now();
                before = now;
            }
            sleep(MONITOR_INTERVAL).await;
        }
    }

    /// Keeps this device on the network, visible to others only if the user allows it.
    async fn stay_online(self: Arc<Self>) {
        loop {
            // The service's agent shares this device then, and has the port.
            let has_service = self.has_service().await;
            let share = !has_service && lock(&self.settings).share;
            let online = if has_service {
                self.clone()
                    .online(false, self.clone().follow_agent())
                    .await
            } else {
                self.clone().online(share, self.service_starts()).await
            };
            if let Err(error) = online {
                let text = match &error {
                    net::Error::Io(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                        "Another copy of Tether is already sharing this device.".into()
                    }
                    _ => error.to_string(),
                };
                self.update(|state| state.share_problem = Some(text));
                if share {
                    // Viewing others does not need the port.
                    if self.clone().online(false, port_is_free()).await.is_ok() {
                        continue;
                    }
                }
                sleep(RETRY_INTERVAL).await;
            }
        }
    }

    /// Returns once the user has changed whether to share, or after `until`.
    async fn online(
        self: Arc<Self>,
        share: bool,
        until: impl Future<Output = ()>,
    ) -> net::Result<()> {
        let port = if share { PORT } else { 0 };
        let name = own_name();
        let (node, mut events) = Node::bind(anywhere(port), &name, Store::open(&self.folder)?)?;
        let discovery = Discovery::start_as(
            node.id(),
            &name,
            share.then_some(PORT),
            crate::system::kind(),
        )?;
        self.update(|state| {
            state.node = Some(node.clone());
            if share {
                state.share_problem = None;
            }
            state.read_wakeable();
        });
        let rights = {
            let shared = self.clone();
            move |id| {
                let settings = lock(&shared.settings);
                let allowed = settings.allows(id, Right::Panel);
                let view_only = !settings.allows(id, Right::Control);
                drop(settings);
                let known = lock(&shared.state).devices.iter().any(|d| d.id == id);
                (allowed && known).then_some(Rights { view_only })
            }
        };
        let user = User::Own(self.folder.clone());
        let tell = {
            let shared = self.clone();
            move |notice| {
                match &notice {
                    Notice::Viewing(device, address) => {
                        shared.log(&format!("{} is viewing, from {address}", device.name));
                    }
                    Notice::Left(device, _) => shared.log(&format!("{} has left", device.name)),
                    Notice::Handed(offer) => shared.take(offer.clone()),
                    _ => {}
                }
                shared.update(|state| state.notice(notice));
            }
        };
        let share_mouse = {
            let (shared, own) = (self.clone(), node.id());
            move |link: net::Mouse| {
                let (settings, id) = (shared.clone(), link.device.id);
                let options = move || {
                    let settings = lock(&settings.settings);
                    let clipboard = settings.allows(id, Right::Clipboard);
                    let allowed = settings.allows(id, Right::Control);
                    allowed.then(|| (settings.mouse_options(), clipboard))
                };
                // Whoever looks at the other device from here has its mouse already.
                if lock(&shared.state).viewing.is_some() {
                    return link.refuse();
                }
                shared.mice.accept(link, own, options);
            }
        };
        // Without sharing, nobody knows the port. Refuse all the same.
        let serve = async {
            if share {
                let options = self.viewer_options();
                share::run(&mut events, options, user, rights, share_mouse, tell).await;
            } else {
                while let Some(event) = events.recv().await {
                    if let Event::Handed(offer) = event {
                        self.take(offer);
                    }
                }
            }
        };
        let _offline = Offline(&self);
        tokio::select! {
            () = serve => {}
            () = self.watch_network(discovery) => {}
            () = self.share_changed.notified() => {}
            () = until => {}
        }
        let _ = timeout(GOODBYE_LIMIT, node.shut_down()).await;
        Ok(())
    }

    /// How a viewer sees this device, if it may.
    fn viewer_options(&self) -> impl Fn(DeviceId) -> Option<host::Options> {
        |id| {
            let settings = lock(&self.settings);
            settings.allows(id, Right::See).then(|| host::Options {
                display: settings.share_display,
                max_fps: settings.share_fps,
                max_mbps: settings.share_mbps,
                view_only: !settings.allows(id, Right::Control),
                clipboard: settings.allows(id, Right::Clipboard),
                clipboard_helper: None,
                second: self.second.clone(),
                dismiss: self.dismiss.clone(),
                shut_out: self.shut_out.clone(),
            })
        }
    }

    async fn pair(
        self: Arc<Self>,
        addresses: Vec<SocketAddr>,
        id: Option<DeviceId>,
        kind: Option<Kind>,
        pin: Pin,
    ) {
        let Some(node) = lock(&self.state).node.clone() else {
            return;
        };
        self.update(|state| state.pairing = Pairing::Busy);
        let pairing = match node.pair(&addresses, id, &pin).await {
            Ok(device) => {
                self.remember(device.id, addresses.clone(), kind);
                self.greet(device.id, addresses);
                Pairing::Done(device.name)
            }
            Err(error) => Pairing::Failed(error.to_string()),
        };
        self.update(|state| {
            state.pairing = pairing;
            state.read_devices();
        });
    }

    /// A phone has brought the code of another device.
    fn take(self: &Arc<Self>, offer: net::ticket::Offer) {
        self.update(|state| state.request = None);
        let pairing = self
            .clone()
            .pair(offer.addresses, Some(offer.id), None, offer.pin);
        tokio::spawn(pairing);
    }

    async fn watch_network(self: &Arc<Self>, mut discovery: Discovery) {
        loop {
            let change = tokio::select! {
                // What has come already goes first, because asking again throws it away.
                biased;
                change = discovery.next() => change,
                () = self.ask_network.notified() => {
                    if let Err(error) = discovery.ask_again() {
                        self.log(&format!("cannot look for devices: {error}"));
                    }
                    continue;
                }
            };
            let Some(change) = change else { break };
            match change {
                Change::Found(found) => {
                    let id = found.device.id;
                    let paired = lock(&self.state).devices.iter().any(|d| d.id == id);
                    if paired {
                        self.remember(id, found.addresses.clone(), found.kind);
                        self.greet(id, found.addresses.clone());
                    }
                    self.update(|state| {
                        state.found.retain(|f| f.device.id != id);
                        state.found.push(found);
                        state
                            .found
                            .sort_by(|a, b| a.device.name.cmp(&b.device.name));
                    });
                    self.tell_viewer_where();
                }
                Change::Lost(id) => self.update(|state| {
                    state.found.retain(|f| f.device.id != id);
                    state.away.awake.retain(|&awake| awake != id);
                    // It may have told us meanwhile how to wake it.
                    state.read_wakeable();
                }),
            }
        }
    }

    /// A device that was asleep or changed networks can come back with another address, so the
    /// viewer has to know the newest ones.
    fn tell_viewer_where(&self) {
        use std::io::Write;
        let settings = lock(&self.settings).clone();
        let mut state = lock(&self.state);
        let Some(id) = state.viewing.as_ref().map(|viewing| viewing.id) else {
            return;
        };
        let device = state.devices.iter().find(|d| d.id == id);
        let new = device.map_or(vec![], |device| state.anywhere(&settings, device));
        if let Some(viewing) = &mut state.viewing
            && !new.is_empty()
            && viewing.addresses != new
            && let Some(input) = &mut viewing.input
        {
            // If it is gone, that is about to be noticed anyway.
            let _ = writeln!(input, "{MOVED}{}", list(&new));
            viewing.addresses = new;
        }
    }

    async fn watch_monitor(self: Arc<Self>) {
        loop {
            let look = || (Monitor::look(), input::gamepad::is_driver_installed());
            let Ok((now, gamepad_driver)) = tokio::task::spawn_blocking(look).await else {
                return;
            };
            let changed = {
                let mut state = lock(&self.state);
                let changed = !state.monitor.busy && state.monitor != now;
                if changed {
                    state.monitor = now;
                }
                let before = std::mem::replace(&mut state.gamepad_driver, gamepad_driver);
                changed || before != gamepad_driver
            };
            if changed {
                self.context.request_repaint();
            }
            sleep(MONITOR_INTERVAL).await;
        }
    }

    /// Follows what the viewer prints.
    fn read_status(&self, output: impl std::io::Read) {
        use std::io::BufRead;
        let mut last = String::new();
        for line in std::io::BufReader::new(output).lines() {
            // The summary at the end starts with an empty line.
            let Some(line) = line.ok().filter(|line| !line.is_empty()) else {
                break;
            };
            if measurements(&line).is_some() {
                last.clone_from(&line);
            } else {
                // How it went until then tells more than each second would.
                for line in [std::mem::take(&mut last), line.clone()] {
                    if !line.is_empty() {
                        self.log(&format!("viewer: {line}"));
                    }
                }
            }
            self.update(|state| {
                // It is no news about the connection, and should stay until it has been read.
                if let Some(note) = line.strip_prefix(viewer::NOTE) {
                    state.tell(note);
                } else if let Some(viewing) = &mut state.viewing {
                    let was_connected = viewing.connected;
                    let is_new = away::connected_to(&line).is_some();
                    viewing.hear(line);
                    if is_new || was_connected && !viewing.connected {
                        self.ask_tailscale.notify_one();
                    }
                }
            });
            self.tell_viewer_where();
        }
        self.log(&format!("viewer: ended. {last}"));
    }
}

pub fn unix_time() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs())
}

async fn port_is_free() {
    while std::net::UdpSocket::bind(anywhere(PORT)).is_err() {
        sleep(RETRY_INTERVAL).await;
    }
}

/// Forgets what only holds while the node is there, also when its task is cancelled.
struct Offline<'a>(&'a Shared);

impl Drop for Offline<'_> {
    fn drop(&mut self) {
        self.0.update(|state| {
            state.node = None;
            state.code = None;
            state.request = None;
            state.found.clear();
            state.viewers.clear();
            state.away.awake.clear();
        });
    }
}

/// The reason that `main` prints, if there is one. The libraries may print other things.
fn last_error(errors: impl std::io::Read) -> Option<String> {
    use std::io::BufRead;
    std::io::BufReader::new(errors)
        .split(b'\n')
        .map_while(std::io::Result::ok)
        .filter_map(|line| {
            let line = String::from_utf8_lossy(&line);
            Some(line.trim().strip_prefix("Error: ")?.to_string())
        })
        .last()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurements_are_told_from_other_words() {
        for (line, words) in [
            (
                " 90 fps   33.8 Mbit/s   delay   7.6 ms (95%: 10.2)",
                Some("7.6 ms, 90 fps"),
            ),
            (
                "280 fps  133.8 Mbit/s   delay  11.6 ms (95%: 12.2)",
                Some("11.6 ms, 280 fps"),
            ),
            ("Connected to PC at 192.0.2.1:48710", None),
        ] {
            assert_eq!(measurements(line).as_deref(), words);
        }
    }

    #[test]
    fn a_device_that_comes_back_as_a_new_one_is_noticed() {
        let device = |digit: &str, name: &str| Device {
            id: digit.repeat(64).parse().unwrap(),
            name: name.into(),
        };
        let (old, other) = (device("a", "Phone"), device("b", "PC"));
        let new = device("c", "Phone");
        let mut state = State {
            devices: vec![old.clone(), other.clone()],
            ..State::default()
        };
        state.look_for_twins(&[old.clone(), other.clone(), device("d", "TV")]);
        assert_eq!(state.twins, None);
        let now = [old.clone(), other.clone(), new.clone()];
        state.look_for_twins(&now);
        assert_eq!(state.twins, Some((new.id, old.id)));
        state.devices = now.to_vec();
        state.look_for_twins(&now);
        assert!(state.twins.is_some(), "it stays until the user has decided");
        state.look_for_twins(&[other, new]);
        assert_eq!(state.twins, None);
    }

    #[test]
    fn the_reason_is_found_among_other_output() {
        let output = b"[lib] noise\r\nError: the devices are not paired\r\nmore\n";
        let reason = last_error(&output[..]);
        assert_eq!(reason.as_deref(), Some("the devices are not paired"));
        assert_eq!(last_error(&b"noise\n"[..]), None);
    }
}
