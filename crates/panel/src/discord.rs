//! The voice channel that the user is in, through the local interface of the Discord app. It needs
//! an application that the user makes at Discord, and their approval in Discord itself.

mod pipe;
mod secret;
mod talk;
#[cfg(test)]
mod tests;
mod view;
mod web;

pub use secret::{forget, has_secret, save_secret};

use crate::config::Current;
use crate::message::{Action, DiscordAction};
use crate::source::Source;
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use talk::{Setting, Shared};
use view::{Phase, View};

const PIPE: &str = r"\\.\pipe\discord-ipc-";

/// What differs in tests.
#[derive(Clone)]
struct Outside {
    prefix: String,
    post: web::Post,
    retry: Duration,
    quiet: Duration,
}

pub(crate) struct Discord {
    config: Arc<Current>,
    outside: Outside,
    /// The secret, and the time of the file that it was in.
    secret: (Option<SystemTime>, Option<String>),
    talk: Option<Running>,
}

/// A conversation with Discord. Dropping it ends its thread at once, wherever that waits, except
/// for an answer of discord.com.
struct Running {
    client: String,
    secret: String,
    shared: Arc<Shared>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shared.wake.stop();
    }
}

impl Discord {
    pub fn new(config: Arc<Current>) -> Self {
        Self::with(
            config,
            Outside {
                prefix: PIPE.into(),
                post: web::post,
                retry: Duration::from_secs(2),
                quiet: Duration::from_secs(10 * 60),
            },
        )
    }

    fn with(config: Arc<Current>, outside: Outside) -> Self {
        Self {
            config,
            outside,
            secret: (None, None),
            talk: None,
        }
    }

    fn secret(&mut self) -> Option<String> {
        let time = secret::time(self.config.folder());
        if time != self.secret.0 {
            self.secret = (time, secret::secret(self.config.folder()));
        }
        self.secret.1.clone()
    }

    /// Starts to talk to Discord, or starts anew if the user has changed something.
    fn view(&mut self) -> View {
        let client = self.config.get().discord_id.trim().to_owned();
        let secret = self.secret();
        let note = if client.is_empty() || secret.is_none() {
            None
        } else if !is_client(&client) {
            Some("The application ID is a long number")
        } else {
            let secret = secret.unwrap_or_default();
            return match self.running(client, secret) {
                Some(talk) => talk.shared.view().clone(),
                None => View::new(Phase::Closed, Some("Windows could not start this")),
            };
        };
        self.talk = None;
        View::new(Phase::Setup, note)
    }

    fn running(&mut self, client: String, secret: String) -> Option<&Running> {
        let is_same = |talk: &Running| talk.client == client && talk.secret == secret;
        if !self.talk.as_ref().is_some_and(is_same) {
            let shared = Arc::new(Shared::new().ok()?);
            let setting = Setting {
                client: client.clone(),
                secret: secret.clone(),
                folder: self.config.folder().to_owned(),
                prefix: self.outside.prefix.clone(),
                post: self.outside.post,
                retry: self.outside.retry,
                quiet: self.outside.quiet,
            };
            let theirs = shared.clone();
            std::thread::Builder::new()
                .name("discord".into())
                .spawn(move || talk::run(&setting, &theirs))
                .ok()?;
            self.talk = Some(Running {
                client,
                secret,
                shared,
            });
        }
        self.talk.as_ref()
    }
}

fn is_client(id: &str) -> bool {
    (15..=20).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit())
}

impl Source for Discord {
    fn read(&mut self) -> Value {
        serde_json::to_value(self.view()).unwrap_or_default()
    }

    fn act(&mut self, action: Action) -> Result<(), String> {
        let Action::Discord(action) = action else {
            return Err("This cannot be done here".into());
        };
        let talk = self.talk.as_ref().ok_or("Discord is not connected")?;
        {
            let view = talk.shared.view();
            if view.state != Phase::Ready {
                return Err("Discord is not connected".into());
            }
            if let DiscordAction::Join(id) = &action
                && !view.channels.iter().any(|channel| channel.id == *id)
            {
                return Err("This channel is not on offer".into());
            }
        }
        talk.shared.order(action);
        Ok(())
    }
}
