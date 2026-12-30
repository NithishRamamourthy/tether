//! The mouse and keyboard that this device shares with another computer.

use super::{Backend, Shared, lock};
use crate::agent::message;
use crate::mice::News;
use crate::settings::Right;
use mouse::Request;
use net::{DeviceId, Error};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::time::sleep;

const LOOK_INTERVAL: Duration = Duration::from_secs(2);

impl Backend {
    pub fn start_mouse(&self, id: DeviceId) {
        self.shared.mouse_is_over.store(false, Relaxed);
        self.state().message = None;
        {
            let mut settings = lock(&self.shared.settings);
            settings.mouse_with = Some(id.to_string());
            self.shared.save(&settings);
        }
        let _inside = self.runtime.enter();
        self.shared.start_mouse(id);
    }

    /// The user wants no more of it, until they start it again.
    pub fn stop_mouse(&self) {
        self.shared.mouse_is_over.store(true, Relaxed);
        self.end_mouse();
    }

    pub(super) fn end_mouse(&self) {
        if self.shared.mice.now().is_some() {
            self.shared.mice.stop();
        } else if self.state().mouse_at_agent.is_some() {
            self.ask_agent_about_mouse(message::Request::StopMouse);
        }
    }

    pub fn pause_mouse(&self, paused: bool) {
        if !self.shared.mice.ask(Request::Pause(paused)) {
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
                let clipboard = settings.clipboard && !settings.forbids(id, Right::Clipboard);
                (settings.mouse_options(), clipboard)
            }
        };
        self.mice.start(id, connect, place, options);
    }

    /// Shares the mouse again with the device from last time, whenever that is there.
    pub(super) async fn share_mouse_by_itself(self: Arc<Self>) {
        loop {
            sleep(LOOK_INTERVAL).await;
            let wanted = {
                let settings = lock(&self.settings);
                let with = settings.mouse_with.as_ref();
                with.filter(|_| settings.mouse_by_itself)
                    .and_then(|id| id.parse::<DeviceId>().ok())
                    .filter(|&id| !settings.forbids(id, Right::Control))
            };
            let Some(id) = wanted.filter(|_| !self.mouse_is_over.load(Relaxed)) else {
                continue;
            };
            // Both devices have started it: both keep the same one of the two connections.
            let (at_agent, own) = {
                let state = lock(&self.state);
                let own = state.node.as_ref().map(|node| node.id().to_string());
                (state.mouse_at_agent.as_ref().map(|m| m.id), own)
            };
            if let (Some(other), Some(ours), Some(own)) = (at_agent, self.mice.now(), own)
                && (ours.id != other || own > other.to_string())
            {
                self.mice.give_up();
                continue;
            }
            let is_free = {
                let state = lock(&self.state);
                state.viewing.is_none()
                    && state.mouse_at_agent.is_none()
                    && state.found.iter().any(|f| f.device.id == id)
                    && state.devices.iter().any(|d| d.id == id)
            };
            if is_free && self.mice.now().is_none() {
                self.start_mouse(id);
            }
        }
    }

    pub(super) fn hear_of_mouse(&self, news: News) {
        match news {
            News::Changed => {
                let now = self.mice.now();
                self.update(|state| state.mouse = now);
            }
            News::Placed(id, side) => {
                let mut settings = lock(&self.settings);
                if settings.sides.insert(id.to_string(), side) != Some(side) {
                    self.save(&settings);
                }
            }
            News::Over(why) => {
                self.mouse_is_over.store(true, Relaxed);
                if let Some(why) = why {
                    self.update(|state| state.fail(why));
                }
            }
        }
    }
}
