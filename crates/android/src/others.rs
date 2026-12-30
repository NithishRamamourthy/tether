//! Other devices that work on this one, and this one as the remote of another.

use crate::app::{News, Reach};
use crate::lock;
use net::{DeviceId, Error, Mouse, Node};
use proto::wire::InputEvent;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use stream::guest::{self, Act};
use stream::hands::Hand;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::sleep;

const RETRY: Duration = Duration::from_secs(2);

/// What the user of this device allows.
#[derive(Default)]
pub struct Others {
    may_control: Mutex<BTreeSet<DeviceId>>,
    /// The size of the screen, while Android lets us work on it.
    screen: Mutex<Option<(u32, u32)>>,
}

impl Others {
    pub fn may_control(&self, ids: BTreeSet<DeviceId>) {
        *lock(&self.may_control) = ids;
    }

    pub fn see(&self, screen: Option<(u32, u32)>) {
        *lock(&self.screen) = screen;
    }

    pub fn may(&self, id: DeviceId) -> bool {
        lock(&self.may_control).contains(&id) && lock(&self.screen).is_some()
    }

    /// Lets a paired device use its mouse and keyboard here, if the user allows that.
    pub fn let_in(self: &Arc<Self>, link: Mouse, news: &News) {
        let id = link.device.id;
        if !self.may(id) {
            return link.refuse();
        }
        let (others, news) = (self.clone(), news.clone());
        tokio::spawn(async move {
            let screen = || lock(&others.screen).unwrap_or((16, 9));
            guest::serve(link, screen, || others.may(id), |act| tell(&news, act)).await;
        });
    }
}

/// In the words that `Hands.kt` knows.
pub fn tell(news: &News, act: Act) {
    let point = |name: &str, (x, y): (u16, u16)| {
        news.tell(&["hand", name, &x.to_string(), &y.to_string()]);
    };
    match act {
        Act::Point(x, y) => point("point", (x, y)),
        Act::Hide => news.tell(&["hand", "hide"]),
        Act::Hand(Hand::Down(at)) => point("down", at),
        Act::Hand(Hand::Move(at)) => point("move", at),
        Act::Hand(Hand::Up) => news.tell(&["hand", "up"]),
        Act::Hand(Hand::Scroll {
            at: (x, y),
            by,
            across,
        }) => {
            let [x, y] = [x, y].map(|n| n.to_string());
            let way = if across { "across" } else { "down" };
            news.tell(&["hand", "scroll", &x, &y, &by.to_string(), way]);
        }
        Act::Hand(Hand::Do(what)) => news.tell(&["hand", "do", what]),
        Act::Hand(Hand::Key(key)) => news.tell(&["hand", "key", key]),
        Act::Hand(Hand::Text(text)) => news.tell(&["hand", "text", text.encode_utf8(&mut [0; 4])]),
    }
}

/// This device as trackpad and keyboard of another one.
pub struct Remote {
    events: Arc<Mutex<Option<UnboundedSender<InputEvent>>>>,
    task: JoinHandle<()>,
}

impl Remote {
    pub fn start(runtime: &Runtime, node: Node, reach: Reach, id: DeviceId, news: News) -> Self {
        let events = Arc::default();
        let task = runtime.spawn(keep(node, reach, id, news, Arc::clone(&events)));
        Self { events, task }
    }

    pub fn send(&self, events: &[InputEvent]) {
        if let Some(sender) = &*lock(&self.events) {
            for event in events {
                let _ = sender.send(*event);
            }
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        // Letting go of the sender ends it politely, and everything held there is let go of.
        if lock(&self.events).take().is_none() {
            self.task.abort();
        }
    }
}

/// Connects, and connects again until the user has had enough.
async fn keep(
    node: Node,
    reach: Reach,
    id: DeviceId,
    news: News,
    events: Arc<Mutex<Option<UnboundedSender<InputEvent>>>>,
) {
    let say = |state: &str| news.tell(&["remote", &id.to_string(), state]);
    loop {
        let addresses = reach.addresses(id).await;
        let result = match node.mouse(&addresses, id).await {
            Ok(link) => {
                let (sender, all) = unbounded_channel();
                *lock(&events) = Some(sender);
                say("open");
                let result = guest::steer(link, all).await;
                if result.is_ok() {
                    return;
                }
                *lock(&events) = None;
                result
            }
            Err(error) => Err(error),
        };
        say(match result {
            Err(Error::NoMouse) => "refused",
            Err(Error::NotPaired) => "unpaired",
            Err(Error::TooOld) => "old",
            _ => "gone",
        });
        sleep(RETRY).await;
    }
}
