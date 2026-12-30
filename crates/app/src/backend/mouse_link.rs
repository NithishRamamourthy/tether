//! The mouse and keyboard that this device shares with others.

use super::{Backend, Shared, lock};
use crate::agent::message;
use crate::mice::News;
use crate::settings::Right;
use mouse::Request;
use net::discovery::Kind;
use net::{DeviceId, Error};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::sleep;

const LOOK_INTERVAL: Duration = Duration::from_secs(2);

impl Backend {
    pub fn start_mouse(&self, id: DeviceId) {
        lock(&self.shared.mouse_is_over).remove(&id);
        self.state().message = None;
        let others = self.shared.mice.all();
        let is_placed = {
            let mut settings = lock(&self.shared.settings);
            let others: Vec<_> = others.iter().map(|other| other.id).collect();
            let side = settings.free_side(id, &others);
            if let Some(side) = side {
                settings.sides.insert(id.to_string(), side);
                settings.mouse_with.insert(id.to_string());
                self.shared.save(&settings);
            }
            side.is_some()
        };
        if !is_placed {
            let why =
                "There is a device at every side already. Stop sharing with one of them first.";
            return self.shared.update(|state| state.fail(why));
        }
        let _inside = self.runtime.enter();
        self.shared.start_mouse(id);
    }

    /// The user wants no more of it, until they start it again.
    pub fn stop_mouse(&self, id: DeviceId) {
        lock(&self.shared.mouse_is_over).insert(id);
        {
            // The last one comes back the next time, as it always did.
            let mut settings = lock(&self.shared.settings);
            if settings.mouse_with.len() > 1 && settings.mouse_with.remove(&id.to_string()) {
                self.shared.save(&settings);
            }
        }
        self.end_mouse(Some(id));
    }

    /// `None` ends it with all of them.
    pub(super) fn end_mouse(&self, id: Option<DeviceId>) {
        self.shared.mice.stop(id);
        let at_agent = self.state().mouse_at_agent.as_ref().map(|mouse| mouse.id);
        if at_agent.is_some() && (id.is_none() || id == at_agent) {
            self.ask_agent_about_mouse(message::Request::StopMouse);
        }
    }

    pub fn pause_mouse(&self, paused: bool) {
        if !self.shared.mice.ask(None, Request::Pause(paused)) {
            self.ask_agent_about_mouse(message::Request::PauseMouse(paused));
        }
    }
}

impl Shared {
    fn start_mouse(self: &Arc<Self>, id: DeviceId) {
        // Its hands would reach this device just as ours reach that one.
        if lock(&self.settings).forbids(id, Right::Control) {
            let why = "It may not control this device. Allow that under Rights first.";
            return self.update(|state| state.fail(why));
        }
        let connect = {
            let shared = self.clone();
            move || {
                let shared = shared.clone();
                async move {
                    let settings = lock(&shared.settings).clone();
                    let (node, addresses) = {
                        let state = lock(&shared.state);
                        let device = state.devices.iter().find(|d| d.id == id);
                        let device = device.ok_or(Error::NotPaired)?;
                        (state.node.clone(), state.addresses(&settings, device))
                    };
                    node.ok_or(Error::Unreachable)?.mouse(&addresses, id).await
                }
            }
        };
        let place = {
            let shared = self.clone();
            move || lock(&shared.settings).side(id)
        };
        let options = {
            let shared = self.clone();
            move || {
                let settings = lock(&shared.settings);
                let clipboard = settings.clipboard && !settings.forbids(id, Right::Clipboard)
                    // These take none this way, and no files either.
                    && !matches!(
                        settings.kinds.get(&id.to_string()),
                        Some(Kind::Phone | Kind::Tv)
                    );
                (settings.mouse_options(), clipboard)
            }
        };
        self.mice.start(id, connect, place, options);
    }

    /// Shares the mouse again with the devices from last time, whenever they are there.
    pub(super) async fn share_mouse_by_itself(self: Arc<Self>) {
        loop {
            sleep(LOOK_INTERVAL).await;
            let wanted = {
                let settings = lock(&self.settings);
                let is_over = lock(&self.mouse_is_over);
                let with = settings.mouse_with.iter();
                with.filter(|_| settings.mouse_by_itself)
                    .filter_map(|id| id.parse::<DeviceId>().ok())
                    .filter(|&id| !settings.forbids(id, Right::Control) && !is_over.contains(&id))
                    .collect::<Vec<_>>()
            };
            if wanted.is_empty() {
                continue;
            }
            // Both devices have started it: both keep the same one of the two connections.
            let (at_agent, own) = {
                let state = lock(&self.state);
                let own = state.node.as_ref().map(|node| node.id().to_string());
                (state.mouse_at_agent.as_ref().map(|m| m.id), own)
            };
            let ours = self.mice.all();
            if let (Some(other), Some(own)) = (at_agent, own) {
                // Two processes cannot both watch the hands here.
                for mouse in &ours {
                    if mouse.id != other || own > other.to_string() {
                        self.mice.give_up(mouse.id);
                    }
                }
                continue;
            }
            for id in wanted {
                let is_free = {
                    let state = lock(&self.state);
                    state.viewing.is_none()
                        && state.found.iter().any(|f| f.device.id == id)
                        && state.devices.iter().any(|d| d.id == id)
                };
                if is_free && ours.iter().all(|mouse| mouse.id != id) {
                    self.start_mouse(id);
                }
            }
        }
    }

    pub(super) fn hear_of_mouse(&self, news: News) {
        match news {
            News::Changed => {
                let now = self.mice.all();
                self.update(|state| state.mice = now);
            }
            News::Placed(id, side) => {
                let mut settings = lock(&self.settings);
                if settings.sides.insert(id.to_string(), side) != Some(side) {
                    self.save(&settings);
                }
            }
            News::Over(id, why) => {
                lock(&self.mouse_is_over).insert(id);
                if let Some(why) = why {
                    self.update(|state| state.fail(why));
                }
            }
        }
    }
}
