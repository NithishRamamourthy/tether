//! What the window does when Tether's service is there. The agent then shares this device, and
//! the window only shows how things are, passes on settings, and asks Windows for administrator
//! rights whenever a new device should be let in.

use super::{Backend, Shared, lock};
use crate::agent::message::{Answer, Request, Status};
use crate::agent::pipe::{Kind, PipeError, ask};
use crate::dialog::{self, Outcome};
use crate::service::{self, State};
use crate::{install, mice, rights, vault};
use net::DeviceId;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Duration;
use tokio::time::sleep;

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const SERVICE_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Reach {
    /// Only the installed copy can have a service.
    pub installed_copy: bool,
    pub service: State,
    /// Windows may be asking the user something.
    pub busy: bool,
    /// Paired by this user, but unknown to the agent, so they cannot connect.
    pub kept_out: Vec<DeviceId>,
    /// The number of the last pairing that the user was told about.
    told: Option<u32>,
}

/// Notices whether something was changed while the agent was being asked. Its answer is then
/// older than the change, and must not undo it.
#[derive(Clone, Default)]
pub struct Changes(Arc<Counters>);

#[derive(Default)]
struct Counters {
    number: AtomicU32,
    under_way: AtomicU32,
}

/// The change is over when this is dropped.
pub struct Change(Changes);

impl Drop for Change {
    fn drop(&mut self) {
        self.0.0.number.fetch_add(1, SeqCst);
        self.0.0.under_way.fetch_sub(1, SeqCst);
    }
}

impl Changes {
    pub fn begin(&self) -> Change {
        self.0.under_way.fetch_add(1, SeqCst);
        self.0.number.fetch_add(1, SeqCst);
        Change(self.clone())
    }

    fn now(&self) -> u32 {
        self.0.number.load(SeqCst)
    }

    fn none_since(&self, number: u32) -> bool {
        self.0.under_way.load(SeqCst) == 0 && self.now() == number
    }
}

impl Backend {
    fn has_service(&self) -> bool {
        self.state().reach.service == State::Running
    }

    /// Passes changed settings on. Returns whether there is an agent to take them.
    pub(super) fn tell_agent(&self) -> bool {
        if !self.has_service() {
            return false;
        }
        let change = self.shared.changes.begin();
        let shared = self.shared.clone();
        self.runtime.spawn(async move {
            let text = lock(&shared.settings).share_text();
            let result = ask(Kind::User, &Request::Settings(text)).await;
            drop(change);
            shared.report(result);
        });
        true
    }

    /// Lets the agent forget a device before the user does. Returns whether there is an agent.
    pub(super) fn forget_at_agent(&self, id: DeviceId) -> bool {
        if !self.has_service() {
            return false;
        }
        let change = self.shared.changes.begin();
        let shared = self.shared.clone();
        self.runtime.spawn(async move {
            let result = ask(Kind::User, &Request::Forget(id)).await;
            if result.is_ok() {
                shared.forget(id);
            }
            drop(change);
            shared.report(result);
        });
        true
    }

    /// Lets the agent end its session. Returns whether there is an agent.
    pub(super) fn dismiss_at_agent(&self, id: DeviceId) -> bool {
        if !self.has_service() {
            return false;
        }
        let shared = self.shared.clone();
        self.runtime.spawn(async move {
            shared.report(ask(Kind::User, &Request::Disconnect(id)).await);
        });
        true
    }

    /// Passes a wish about the shared mouse on.
    pub(super) fn ask_agent_about_mouse(&self, request: Request) {
        if !self.has_service() {
            return;
        }
        let shared = self.shared.clone();
        self.runtime.spawn(async move {
            shared.report(ask(Kind::User, &request).await);
        });
    }

    /// Shows a code by way of the agent. Returns whether there is one.
    pub(super) fn show_agent_pin(&self) -> bool {
        let has_service = self.has_service();
        if has_service {
            self.administrate("service show-code".into(), "");
        }
        has_service
    }

    pub fn turn_reach_on(&self) {
        self.with_user(
            "service add",
            "Paired devices can connect before you sign in.",
        );
    }

    pub fn turn_reach_off(&self) {
        let done = "Paired devices can connect only while Tether is open.";
        self.administrate("service remove".into(), done);
    }

    /// Lets the devices in that the agent does not know.
    pub fn let_in(&self) {
        self.with_user("service trust", "The device can connect now.");
    }

    fn with_user(&self, command: &str, done: &'static str) {
        match rights::own_user() {
            Ok(user) => self.administrate(format!("{command} --user {user}"), done),
            Err(error) => self.state().fail(error),
        }
    }

    /// Runs one of our own commands with administrator rights. It shows its errors itself.
    fn administrate(&self, command: String, done: &'static str) {
        {
            let mut state = self.state();
            if std::mem::replace(&mut state.reach.busy, true) {
                return;
            }
            state.message = None;
        }
        let shared = self.shared.clone();
        self.runtime.spawn_blocking(move || {
            let result = std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|program| {
                    dialog::as_administrator(&program, &command).map_err(|e| e.to_string())
                });
            let service = service::state();
            shared.update(|state| {
                state.reach.busy = false;
                state.reach.service = service;
                match result {
                    Ok(Outcome::Done) if !done.is_empty() => state.tell(done),
                    Ok(_) => {}
                    Err(error) => state.fail(error),
                }
            });
            // The port changes hands.
            shared.share_changed.notify_one();
        });
    }

    /// Starts the installation, which quits this window once the user has agreed.
    pub fn install(&self) {
        let started = std::env::current_exe()
            .and_then(|program| std::process::Command::new(program).arg("install").spawn());
        if let Err(error) = started {
            self.state().fail(error);
        }
    }
}

impl Shared {
    fn report(&self, result: Result<Answer, PipeError>) {
        if let Err(error) = result {
            self.update(|state| state.fail(format!("Not changed: {error}.")));
        }
    }

    pub(super) async fn has_service(&self) -> bool {
        let state = tokio::task::spawn_blocking(service::state).await;
        let state = state.unwrap_or_default();
        let changed = {
            let reach = &mut lock(&self.state).reach;
            reach.installed_copy = self.installed_copy;
            std::mem::replace(&mut reach.service, state) != state
        };
        if changed {
            self.context.request_repaint();
        }
        state == State::Running
    }

    /// Returns once the service has started.
    pub(super) async fn service_starts(&self) {
        while !self.has_service().await {
            sleep(SERVICE_INTERVAL).await;
        }
    }

    /// Shows how the agent is. Returns once the service has stopped.
    pub(super) async fn follow_agent(self: Arc<Self>) {
        while self.has_service().await {
            let before = self.changes.now();
            match ask(Kind::User, &Request::Status).await {
                Ok(Answer::Status(status)) => self.hear(*status, before),
                Ok(_) => {}
                Err(PipeError::Io(_) | PipeError::Silent) => self.update(|state| {
                    state.share_problem = Some("Tether's service is starting.".into());
                }),
                Err(error) => {
                    self.update(|state| state.share_problem = Some(format!("{error}.")));
                }
            }
            sleep(POLL_INTERVAL).await;
        }
        self.update(|state| {
            state.viewers.clear();
            state.mouse_at_agent = None;
            state.reach.kept_out.clear();
        });
    }

    /// `before` is the state of [`Changes`] from before the agent was asked.
    fn hear(&self, status: Status, before: u32) {
        let own = lock(&self.state).node.as_ref().map(|node| node.id());
        if own != Some(status.id) {
            if own.is_some() {
                self.update(|state| {
                    state.share_problem =
                        Some("Another user of this device decides who can connect.".into());
                });
            }
            return;
        }
        {
            let mut settings = lock(&self.settings);
            if !self.changes.none_since(before) {
                return;
            }
            if settings.share_text() != status.settings {
                settings.share_like(&status.settings);
                self.save(&settings);
            }
        }
        self.update(|state| {
            let Some(node) = state.node.clone() else {
                return;
            };
            // A device that paired with the agent's code can be viewed from here as well.
            for device in vault::new_devices(&status.devices, &state.devices, own) {
                if let Err(error) = node.store().trust(device) {
                    state.fail(error);
                }
            }
            state.read_devices();
            let unknown = vault::new_devices(&state.devices, &status.devices, own);
            state.reach.kept_out = unknown.iter().map(|d| d.id).collect();
            state.viewers = status.viewers;
            let mouse = status.mouse.map(|mouse| mice::Shared {
                id: mouse.id,
                connected: true,
                paused: mouse.paused,
                there: mouse.there,
                status: "",
            });
            state.mouse_at_agent = mouse;
            state.share_problem = status.problem;
            let paired = status.paired;
            let told = state.reach.told.replace(paired.number);
            if told.is_some_and(|told| told != paired.number) && paired.number != 0 {
                if paired.worked {
                    state.tell(format!("Paired with {}.", paired.words));
                } else {
                    state.fail(format!("Pairing failed: {}.", paired.words));
                }
            }
        });
    }
}

pub fn is_installed_copy() -> bool {
    install::is_installed_copy()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_from_before_a_change_does_not_count() {
        let changes = Changes::default();
        let asked = changes.now();
        assert!(changes.none_since(asked));
        let change = changes.begin();
        assert!(!changes.none_since(asked));
        let asked_meanwhile = changes.now();
        assert!(!changes.none_since(asked_meanwhile));
        drop(change);
        assert!(!changes.none_since(asked) && !changes.none_since(asked_meanwhile));
        assert!(changes.none_since(changes.now()));
    }
}
