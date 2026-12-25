//! Everything the window does that can take time. It works in the background and leaves its
//! results in [`State`], which the window draws.

mod away;
pub mod reach;

use crate::settings::Settings;
use crate::share::{self, Notice};
use crate::{anywhere, own_name};
use away::Away;
use net::discovery::{Change, Discovery, Found};
use net::{Device, DeviceId, Node, PORT, Pin, Store};
use reach::{Changes, Reach};
use std::net::{IpAddr, SocketAddr};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// As long as `Node` accepts it.
const PIN_LIFETIME: Duration = Duration::from_secs(120);
const MONITOR_INTERVAL: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
const GOODBYE_LIMIT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct State {
    pub devices: Vec<Device>,
    pub found: Vec<Found>,
    /// Why nobody can view this device, although the user allows it.
    pub share_problem: Option<String>,
    pub viewed_by: Option<String>,
    pub pin: Option<(Pin, Instant)>,
    pub pairing: Pairing,
    pub viewing: Option<Viewing>,
    pub monitor: Monitor,
    pub gamepad_driver: bool,
    pub reach: Reach,
    pub message: Option<Message>,
    pub away: Away,
    node: Option<Node>,
}

#[derive(Default, PartialEq)]
pub enum Pairing {
    #[default]
    Idle,
    Busy,
    Failed(String),
    Done(String),
}

pub struct Viewing {
    pub id: DeviceId,
    /// What is going on, or how it is going once `connected`.
    pub status: String,
    pub connected: bool,
    pub second_monitor: bool,
    /// The address that it is connected to.
    at: Option<IpAddr>,
    /// Dropping it asks the viewer to quit.
    input: Option<ChildStdin>,
}

impl Viewing {
    /// Takes in what the viewer says.
    fn hear(&mut self, line: String) {
        if self.input.is_none() {
            return; // It is about to quit.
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
    pub in_use: bool,
    /// The virtual speaker is installed.
    pub speaker: bool,
    /// Windows may be asking the user something.
    pub busy: bool,
}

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
    /// The user is about to need fresh news from Tailscale.
    ask_tailscale: Notify,
    second: host::second::SecondMonitor,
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
        let shared = Arc::new(Shared {
            context,
            settings: Mutex::new(Settings::load(&folder)?),
            folder,
            state: Mutex::new(state),
            share_changed: Notify::new(),
            ask_tailscale: Notify::new(),
            second: Default::default(),
            changes: Changes::default(),
            installed_copy: reach::is_installed_copy(),
        });
        let runtime = Runtime::new()?;
        runtime.spawn(shared.clone().stay_online());
        runtime.spawn(shared.clone().watch_monitor());
        runtime.spawn(shared.clone().watch_tailscale());
        Ok(Self { runtime, shared })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.shared.state)
    }

    pub fn settings(&self) -> Settings {
        lock(&self.shared.settings).clone()
    }

    pub fn change_settings(&self, new: Settings) {
        // Before the lock, so that an older answer of the agent cannot undo this.
        let _change = self.shared.changes.begin();
        let old = std::mem::replace(&mut *lock(&self.shared.settings), new.clone());
        self.shared.save(&new);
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
        match node.show_pin() {
            Ok(pin) => {
                state.pin = Some((pin, Instant::now() + PIN_LIFETIME));
                state.message = None;
            }
            Err(error) => state.fail(error),
        }
    }

    pub fn hide_pin(&self) {
        self.state().hide_pin();
    }

    pub fn pair(&self, target: Target, pin: Pin) {
        let mut state = self.state();
        let Some(node) = state.node.clone() else {
            return;
        };
        state.pairing = Pairing::Busy;
        let shared = self.shared.clone();
        self.runtime.spawn(async move {
            let (addresses, id) = match target {
                Target::Found(found) => (found.addresses, Some(found.device.id)),
                Target::Address(ip) => (vec![SocketAddr::from((ip, PORT))], None),
            };
            let result = node.pair(&addresses, id, &pin).await;
            let pairing = match result {
                Ok(device) => {
                    shared.remember(device.id, addresses.clone());
                    shared.greet(device.id, addresses);
                    Pairing::Done(device.name)
                }
                Err(error) => Pairing::Failed(error.to_string()),
            };
            shared.update(|state| {
                state.pairing = pairing;
                state.read_devices();
            });
        });
    }

    pub fn forget(&self, id: DeviceId) {
        if !self.forget_at_agent(id) {
            self.shared.forget(id);
        }
    }

    /// Starts the viewer as a process of its own, so that nothing here can disturb it.
    pub fn view(&self, id: DeviceId, second_monitor: bool) {
        let settings = self.settings();
        let mut state = self.state();
        if state.viewing.is_some() {
            return;
        }
        state.message = None;
        let device = state.devices.iter().find(|d| d.id == id);
        let addresses = device.map_or(vec![], |device| state.addresses(&settings, device));
        self.shared.ask_tailscale.notify_one();
        if addresses.is_empty() {
            return state.fail("This device was not found on the network.");
        }
        let addresses: Vec<String> = addresses.iter().map(ToString::to_string).collect();
        let mut options = settings.view_options();
        if second_monitor {
            options.push("--second-monitor".into());
        }
        let started = std::env::current_exe().and_then(|program| {
            Command::new(program)
                .args(["view", "--quit-with-input", "--device", &id.to_string()])
                .args(["--at", &addresses.join(",")])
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
            at: None,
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

    fn fail(&mut self, error: impl ToString) {
        self.message = Some(Message {
            text: error.to_string(),
            is_error: true,
        });
    }

    fn hide_pin(&mut self) {
        if let Some(node) = &self.node {
            node.hide_pin();
        }
        self.pin = None;
    }

    fn read_devices(&mut self) {
        let devices = self.node.as_ref().map(|node| node.store().devices());
        match devices {
            Some(Ok(devices)) => {
                self.devices = devices;
                self.read_wakeable();
            }
            Some(Err(error)) => self.fail(error),
            None => {}
        }
    }

    fn notice(&mut self, notice: Notice) {
        match notice {
            Notice::Paired(device) => {
                self.pin = None;
                self.read_devices();
                self.tell(format!("Paired with {}.", device.name));
            }
            Notice::PairingFailed(error) => {
                // Whoever sits here decides whether there is another try.
                self.hide_pin();
                self.fail(format!("Pairing failed: {error}."));
            }
            Notice::Viewing(name, _) => self.viewed_by = Some(name),
            Notice::Left(name, error) => {
                self.viewed_by = None;
                // Most sessions end with a closed connection. That is no problem.
                if let Some(error) = error
                    && !matches!(error, host::HostError::Net(_))
                {
                    self.fail(format!("{name} was disconnected: {error}."));
                }
            }
        }
    }
}

impl Monitor {
    fn look() -> Self {
        Self {
            installed: monitor::is_installed(),
            in_use: monitor::is_attached(),
            speaker: audio::speaker::is_installed(),
            busy: false,
        }
    }
}

impl Shared {
    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut lock(&self.state));
        self.context.request_repaint();
    }

    fn save(&self, settings: &Settings) {
        if let Err(error) = settings.save(&self.folder) {
            self.update(|state| state.fail(format!("The settings were not saved: {error}.")));
        }
    }

    fn forget(&self, id: DeviceId) {
        self.update(|state| {
            if let Some(node) = &state.node
                && let Err(error) = node.store().remove(id)
            {
                state.fail(error);
            }
            state.read_devices();
        });
        let mut settings = lock(&self.settings);
        settings.addresses.remove(&id.to_string());
        self.save(&settings);
    }

    /// Keeps the addresses of a paired device for when discovery cannot find it.
    fn remember(&self, id: DeviceId, addresses: Vec<SocketAddr>) {
        let mut settings = lock(&self.settings);
        let known = settings.addresses.entry(id.to_string()).or_default();
        if *known != addresses {
            *known = addresses;
            self.save(&settings);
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
        let discovery = Discovery::start(node.id(), &name, share.then_some(PORT))?;
        self.update(|state| {
            state.node = Some(node.clone());
            if share {
                state.share_problem = None;
            }
            state.read_wakeable();
        });
        let options = || {
            let settings = lock(&self.settings);
            host::Options {
                display: settings.share_display,
                max_fps: settings.share_fps,
                max_mbps: settings.share_mbps,
                view_only: settings.share_view_only,
                clipboard: settings.share_clipboard,
                second: self.second.clone(),
            }
        };
        let tell = {
            let shared = self.clone();
            move |notice| shared.update(|state| state.notice(notice))
        };
        // Without sharing, nobody knows the port. Refuse all the same.
        let serve = async {
            if share {
                share::run(&mut events, options, tell).await;
            } else {
                while events.recv().await.is_some() {}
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

    async fn watch_network(self: &Arc<Self>, mut discovery: Discovery) {
        while let Some(change) = discovery.next().await {
            match change {
                Change::Found(found) => {
                    let id = found.device.id;
                    let paired = lock(&self.state).devices.iter().any(|d| d.id == id);
                    if paired {
                        self.remember(id, found.addresses.clone());
                        self.greet(id, found.addresses.clone());
                    }
                    self.update(|state| {
                        state.found.retain(|f| f.device.id != id);
                        state.found.push(found);
                        state
                            .found
                            .sort_by(|a, b| a.device.name.cmp(&b.device.name));
                    });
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
        for line in std::io::BufReader::new(output).lines() {
            let Ok(line) = line else { return };
            // The summary at the end starts with an empty line.
            if line.is_empty() {
                return;
            }
            self.update(|state| {
                // It is no news about the connection, and should stay until it has been read.
                if let Some(note) = line.strip_prefix(viewer::NOTE) {
                    state.tell(note);
                } else if let Some(viewing) = &mut state.viewing {
                    if away::connected_to(&line).is_some() {
                        self.ask_tailscale.notify_one();
                    }
                    viewing.hear(line);
                }
            });
        }
    }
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
            state.pin = None;
            state.found.clear();
            state.viewed_by = None;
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
    fn the_reason_is_found_among_other_output() {
        let output = b"[lib] noise\r\nError: the devices are not paired\r\nmore\n";
        let reason = last_error(&output[..]);
        assert_eq!(reason.as_deref(), Some("the devices are not paired"));
        assert_eq!(last_error(&b"noise\n"[..]), None);
    }
}
