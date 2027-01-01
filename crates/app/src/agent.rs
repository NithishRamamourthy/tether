//! Lets paired devices view this one before anyone signs in, and shows them the lock screen and
//! permission prompts.
//!
//! The Windows service starts this program in the session at this machine's screen, with the
//! rights of the system: nobody else may see or control those two. It replaces the sharing that
//! the user's window does otherwise. The window then only shows how things are.
//!
//! The service holds the other end of our input, and closes it to stop us. Our output goes to
//! the service as well. It understands a single byte, [`ATTENTION`].

pub mod message;
pub mod pipe;

use crate::deck::{Rights, User};
use crate::mice::Mice;
use crate::settings::{Right, Settings};
use crate::share::{self, Notice};
use crate::{anywhere, helper, own_name, rights, vault};
use message::{Answer, Paired, Request, Status};
use net::discovery::Discovery;
use net::{Device, Node, PORT, Store};
use pipe::Kind;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};

/// Asks the service to press Ctrl+Alt+Del.
pub const ATTENTION: u8 = 0x1b;

const RETRY_INTERVAL: Duration = Duration::from_secs(5);
const GOODBYE_LIMIT: Duration = Duration::from_secs(1);
/// The service ends us by force after a little more than this.
const END_LIMIT: Duration = Duration::from_secs(3);

struct Agent {
    folder: PathBuf,
    store: Store,
    settings: Mutex<Settings>,
    state: Mutex<State>,
    /// Go offline, and come back with the settings and devices as they are now.
    restart: Notify,
    second: host::second::SecondMonitor,
    dismiss: host::Dismiss,
    mice: Arc<Mice>,
}

#[derive(Default)]
struct State {
    node: Option<Node>,
    viewers: Vec<Device>,
    problem: Option<String>,
    paired: Paired,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn run() -> crate::Result<()> {
    if !host::desktop::is_system() {
        return Err("only Tether's service starts this".into());
    }
    rights::restrict_libraries()?;
    let folder = vault::open()?;
    let result = run_in(folder.clone());
    if let Err(error) = &result {
        vault::log(&folder, &format!("agent failed: {error}"));
    }
    result
}

fn run_in(folder: PathBuf) -> crate::Result<()> {
    host::speaker::start(&folder);
    host::desktop::on_news({
        let folder = folder.clone();
        move |line| vault::log(&folder, line)
    });
    media::process::prepare()?;
    let agent = Arc::new(Agent {
        store: vault::store(&folder),
        settings: Mutex::new(Settings::load(&folder)?),
        folder,
        state: Mutex::default(),
        restart: Notify::new(),
        second: Default::default(),
        dismiss: Default::default(),
        // The window asks how it is.
        mice: Mice::new(|_| {}, Some(helper::clipboard())),
    });
    if agent.store.id()?.is_none() {
        return Err("there is no identity; turn the service off and on again in Tether".into());
    }
    host::desktop::on_secure_attention(|| {
        let mut service = std::io::stdout();
        let _ = service
            .write_all(&[ATTENTION])
            .and_then(|()| service.flush());
    });
    let quit = Arc::new(Notify::new());
    std::thread::spawn({
        let quit = quit.clone();
        move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            quit.notify_one();
            // Whatever hangs must not outlive this, or it would be in the way of the next agent.
            std::thread::sleep(END_LIMIT);
            std::process::exit(1);
        }
    });
    agent.log("agent started");
    let runtime = tokio::runtime::Runtime::new()?;
    for kind in [Kind::User, Kind::Administrator] {
        runtime.spawn(agent.clone().answer(kind));
    }
    runtime.block_on(async {
        tokio::select! {
            () = agent.clone().stay_online() => {}
            () = quit.notified() => {}
        }
        // This also lets go of all keys that a viewer holds down.
        let node = lock(&agent.state).node.take();
        if let Some(node) = node {
            let _ = timeout(GOODBYE_LIMIT, node.shut_down()).await;
        }
    });
    runtime.shutdown_timeout(GOODBYE_LIMIT);
    agent.log("agent ended");
    Ok(())
}

impl Agent {
    fn log(&self, line: &str) {
        vault::log(&self.folder, line);
    }

    async fn answer(self: Arc<Self>, kind: Kind) {
        loop {
            let agent = self.clone();
            let result = pipe::serve(kind, move |request| agent.handle(request, kind)).await;
            if let Err(error) = result {
                self.log(&format!("{kind:?} pipe: {error}"));
            }
            sleep(RETRY_INTERVAL).await;
        }
    }

    fn handle(&self, request: Request, from: Kind) -> Answer {
        if request.needs_administrator() && from != Kind::Administrator {
            return Answer::Failed("this needs administrator rights".into());
        }
        let result = match request {
            Request::Status => self.status(),
            Request::Settings(text) => self.change_settings(&text),
            Request::Forget(id) => self.store.remove(id).map(|()| {
                // It may be connected at this moment.
                self.restart.notify_one();
                Answer::Done
            }),
            Request::Disconnect(id) => {
                self.dismiss.ask(Some(id));
                Ok(Answer::Done)
            }
            Request::PauseMouse(paused) => {
                self.mice.ask(None, mouse::Request::Pause(paused));
                Ok(Answer::Done)
            }
            Request::StopMouse => {
                self.mice.stop(None);
                Ok(Answer::Done)
            }
            Request::ShowPin => match &lock(&self.state).node {
                Some(node) => node.show_pin().map(|pin| Answer::Pin(pin.to_string())),
                None => Ok(Answer::Failed("connections are not allowed now".into())),
            },
            Request::HidePin => {
                if let Some(node) = &lock(&self.state).node {
                    node.hide_pin();
                }
                Ok(Answer::Done)
            }
        };
        result.unwrap_or_else(|error| Answer::Failed(error.to_string()))
    }

    fn status(&self) -> net::Result<Answer> {
        let Some(id) = self.store.id()? else {
            return Ok(Answer::Failed("there is no identity".into()));
        };
        let devices = self.store.devices()?;
        let settings = lock(&self.settings).share_text();
        // It only lets others in, and then no second one.
        let mouse = self.mice.all().into_iter().find(|now| now.connected);
        let state = lock(&self.state);
        Ok(Answer::Status(Box::new(Status {
            id,
            devices,
            viewers: state.viewers.clone(),
            problem: state.problem.clone(),
            paired: state.paired.clone(),
            settings,
            mouse: mouse.map(|now| message::Mouse {
                id: now.id,
                paused: now.paused,
                there: now.there,
            }),
        })))
    }

    fn change_settings(&self, text: &str) -> net::Result<Answer> {
        let mut settings = lock(&self.settings);
        let old = settings.clone();
        settings.share_like(text);
        if *settings != old {
            settings.save(&self.folder)?;
            if settings.share != old.share {
                self.restart.notify_one();
            }
            // What a device has lost must not go on until its session ends by itself.
            for device in &lock(&self.state).viewers {
                if settings.takes_from(&old, device.id) {
                    self.dismiss.ask(Some(device.id));
                }
            }
            for mouse in self.mice.all() {
                if settings.takes_from(&old, mouse.id) {
                    self.mice.stop(Some(mouse.id));
                }
            }
        }
        Ok(Answer::Done)
    }

    async fn stay_online(self: Arc<Self>) {
        loop {
            if !lock(&self.settings).share {
                self.restart.notified().await;
                continue;
            }
            if let Err(error) = self.clone().online().await {
                let text = match &error {
                    net::Error::Io(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                        "Another program uses Tether's port. Quit other copies of Tether.".into()
                    }
                    _ => error.to_string(),
                };
                let new = lock(&self.state).problem.replace(text.clone()) != Some(text.clone());
                if new {
                    self.log(&text);
                }
                tokio::select! {
                    () = sleep(RETRY_INTERVAL) => {}
                    () = self.restart.notified() => {}
                }
            }
        }
    }

    /// Returns once it has to start over.
    async fn online(self: Arc<Self>) -> net::Result<()> {
        let name = own_name();
        let store = vault::store(&self.folder);
        let (node, mut events) = Node::bind(anywhere(PORT), &name, store)?;
        let _announced = Discovery::start_as(node.id(), &name, Some(PORT), crate::system::kind())?;
        {
            let mut state = lock(&self.state);
            state.node = Some(node.clone());
            state.problem = None;
        }
        // Each option is named here on purpose, so that a new one needs a decision. This process has
        // all rights. Whatever reads files or the clipboard for the viewer must run elsewhere: here
        // it would reach what the user at the screen may not.
        let options = |id| {
            let settings = lock(&self.settings);
            settings.allows(id, Right::See).then(|| host::Options {
                display: settings.share_display,
                max_fps: settings.share_fps,
                max_mbps: settings.share_mbps,
                view_only: !settings.allows(id, Right::Control),
                clipboard: settings.allows(id, Right::Clipboard),
                clipboard_helper: Some(helper::clipboard()),
                second: self.second.clone(),
                dismiss: self.dismiss.clone(),
                // It never is.
                shut_out: Default::default(),
            })
        };
        let rights = {
            let agent = self.clone();
            move |id| {
                let settings = lock(&agent.settings);
                let known = agent.store.find(id).is_ok_and(|device| device.is_some());
                (settings.allows(id, Right::Panel) && known).then_some(Rights {
                    view_only: !settings.allows(id, Right::Control),
                })
            }
        };
        let share_mouse = {
            let (agent, own) = (self.clone(), node.id());
            move |link: net::Mouse| {
                agent.log(&format!("{} shares its mouse", link.device.name));
                let (settings, id) = (agent.clone(), link.device.id);
                let options = move || {
                    let settings = lock(&settings.settings);
                    let clipboard = settings.allows(id, Right::Clipboard);
                    let allowed = settings.allows(id, Right::Control);
                    allowed.then(|| (settings.mouse_options(), clipboard))
                };
                agent.mice.accept(link, own, options);
            }
        };
        let tell = {
            let agent = self.clone();
            move |notice| agent.notice(notice)
        };
        tokio::select! {
            () = share::run(&mut events, options, User::SignedIn, rights, share_mouse, tell) => {}
            () = self.restart.notified() => {}
        }
        self.mice.stop(None);
        {
            let mut state = lock(&self.state);
            state.node = None;
            state.viewers.clear();
        }
        let _ = timeout(GOODBYE_LIMIT, node.shut_down()).await;
        Ok(())
    }

    fn notice(&self, notice: Notice) {
        let line = {
            let mut state = lock(&self.state);
            match notice {
                // The window asks for those, and gets them itself.
                Notice::Handed(_) => return,
                Notice::Paired(device) => {
                    state.paired.number += 1;
                    state.paired.worked = true;
                    state.paired.words = device.name;
                    "a device was paired".into()
                }
                Notice::PairingFailed(error) => {
                    // Anyone on the network can send a wrong code. Only the last one ends it.
                    if !state.node.as_ref().is_some_and(net::Node::is_pairing) {
                        state.paired.number += 1;
                        state.paired.worked = false;
                        state.paired.words = error.to_string();
                    }
                    format!("pairing failed: {error}")
                }
                Notice::Viewing(device, address) => {
                    let line = format!("{} is viewing, from {address}", device.name);
                    state.viewers.push(device);
                    line
                }
                Notice::Left(device, error) => {
                    state.viewers.retain(|other| other.id != device.id);
                    let name = device.name;
                    match error {
                        Some(error) => format!("{name} left: {error}"),
                        None => format!("{name} left"),
                    }
                }
            }
        };
        self.log(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str) -> Agent {
        let folder =
            std::env::temp_dir().join(format!("tether-agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        let user = Store::open(folder.join("user")).unwrap();
        user.own_id().unwrap();
        let store = vault::store(&folder);
        store.take_over(&user, &[]).unwrap();
        Agent {
            store,
            folder,
            settings: Mutex::default(),
            state: Mutex::default(),
            restart: Notify::new(),
            second: Default::default(),
            dismiss: Default::default(),
            mice: Mice::new(|_| {}, None),
        }
    }

    #[tokio::test]
    async fn only_an_administrator_gets_a_pin() {
        let agent = agent("pin");
        let local = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let (node, _events) = Node::bind(local, "x", vault::store(&agent.folder)).unwrap();
        for request in [Request::ShowPin, Request::HidePin] {
            let answer = agent.handle(request, Kind::User);
            assert!(matches!(answer, Answer::Failed(_)), "{answer:?}");
        }
        // Not online yet.
        let answer = agent.handle(Request::ShowPin, Kind::Administrator);
        assert!(matches!(answer, Answer::Failed(_)));
        lock(&agent.state).node = Some(node);
        let answer = agent.handle(Request::ShowPin, Kind::Administrator);
        assert!(matches!(answer, Answer::Pin(pin) if pin.len() == 6));
    }

    #[test]
    fn a_user_can_change_sharing_and_nothing_else() {
        let agent = agent("settings");
        let text = "share = false\nshare_mbps = 20\nvsync = true\naddress.x = 1.2.3.4:5".into();
        assert_eq!(
            agent.handle(Request::Settings(text), Kind::User),
            Answer::Done
        );
        let saved = Settings::load(&agent.folder).unwrap();
        let expected = Settings {
            share: false,
            share_mbps: Some(20),
            ..Settings::default()
        };
        assert_eq!(saved, expected);
        let Answer::Status(status) = agent.handle(Request::Status, Kind::User) else {
            panic!("no status");
        };
        assert_eq!(status.settings, expected.share_text());
        assert_eq!(Some(status.id), agent.store.id().unwrap());
    }

    #[test]
    fn a_failed_pairing_is_told_once_with_a_new_number() {
        let agent = agent("notice");
        agent.notice(Notice::PairingFailed(net::Error::WrongPin));
        agent.notice(Notice::PairingFailed(net::Error::WrongPin));
        let paired = lock(&agent.state).paired.clone();
        assert_eq!((paired.number, paired.worked), (2, false));
    }
}
