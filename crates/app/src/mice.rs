//! The shared mouse of this computer, for the window and the service's agent alike. Several others
//! can share it, whichever side has started that.
//!
//! Somebody who shares already lets nobody else in, and only goes to others. So the computers never
//! stand in a ring, where the mouse would have two ways to go.

use mouse::{End, Options, Request, Table};
use net::media::Role;
use net::{DeviceId, Error};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::sleep;

const RETRY_INTERVAL: Duration = Duration::from_secs(3);

/// How the shared mouse is, for the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Shared {
    pub id: DeviceId,
    pub connected: bool,
    pub paused: bool,
    /// Whether the mouse is on that device. `None` until it has crossed once.
    pub there: Option<bool>,
    /// What is going on while it is not connected.
    pub status: &'static str,
}

struct Current {
    number: u64,
    shared: Shared,
    /// This side connects, and connects again when the connection is lost.
    started_here: bool,
    requests: Option<UnboundedSender<Request>>,
    /// [`Mice::stop`] was called, so its end is no news.
    is_stopping: bool,
    task: Option<JoinHandle<()>>,
}

/// What the owner should do about it.
pub enum News {
    /// [`Mice::all`] has changed.
    Changed,
    /// The other device has said where this one stands.
    Placed(DeviceId, mouse::Side),
    /// A person has ended it at that device, or it cannot work at all, for this reason. So it
    /// should not start by itself.
    Over(DeviceId, Option<String>),
}

pub struct Mice {
    current: Mutex<Vec<Current>>,
    table: Table,
    count: Mutex<u64>,
    tell: Box<dyn Fn(News) + Send + Sync>,
    /// Does the clipboard's work if this process has too many rights for it.
    helper: Option<clipboard::Helper>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Mice {
    /// `tell` must not lock what is locked while one of the methods here is called.
    pub fn new(
        tell: impl Fn(News) + Send + Sync + 'static,
        helper: Option<clipboard::Helper>,
    ) -> Arc<Self> {
        Arc::new(Self {
            current: Mutex::default(),
            table: Table::default(),
            count: Mutex::default(),
            tell: Box::new(tell),
            helper,
        })
    }

    pub fn all(&self) -> Vec<Shared> {
        let current = lock(&self.current);
        current.iter().map(|c| c.shared.clone()).collect()
    }

    /// `None` asks all of them. Returns whether there is one to ask.
    pub fn ask(&self, id: Option<DeviceId>, request: Request) -> bool {
        let current = lock(&self.current);
        let mut asked = false;
        for one in current
            .iter()
            .filter(|c| id.is_none_or(|id| c.shared.id == id))
        {
            let requests = one.requests.as_ref();
            asked |= requests.is_some_and(|requests| requests.send(request).is_ok());
        }
        asked
    }

    /// Ends it. The other device hears that this is no accident. `None` ends all of them.
    pub fn stop(&self, id: Option<DeviceId>) {
        let mut waiting = Vec::new();
        for one in &mut *lock(&self.current) {
            if id.is_none_or(|id| one.shared.id == id) {
                one.is_stopping = true;
                let requests = one.requests.as_ref();
                if !requests.is_some_and(|requests| requests.send(Request::Stop).is_ok()) {
                    waiting.push(one.shared.id);
                }
            }
        }
        for id in waiting {
            self.give_up(id);
        }
    }

    /// Ends it as if the connection had broken.
    pub fn give_up(&self, id: DeviceId) {
        self.remove(|c| c.shared.id == id);
        (self.tell)(News::Changed);
    }

    fn remove(&self, which: impl Fn(&Current) -> bool) {
        let old: Vec<_> = lock(&self.current).extract_if(.., |c| which(c)).collect();
        for task in old.into_iter().filter_map(|old| old.task) {
            task.abort();
        }
    }

    fn stopped(&self, number: u64) {
        let by_them = {
            let current = lock(&self.current);
            let current = current.iter().find(|c| c.number == number);
            current.filter(|c| !c.is_stopping).map(|c| c.shared.id)
        };
        if let Some(id) = by_them {
            (self.tell)(News::Over(id, None));
        }
    }

    fn change(&self, number: u64, change: impl FnOnce(&mut Current)) {
        if let Some(current) = lock(&self.current).iter_mut().find(|c| c.number == number) {
            change(current);
        }
        (self.tell)(News::Changed);
    }

    /// Puts a new one in the place of the old one for the same device, which ends.
    fn begin<F: Future<Output = ()> + Send + 'static>(
        self: &Arc<Self>,
        id: DeviceId,
        started_here: bool,
        work: impl FnOnce(u64) -> F,
    ) {
        let number = {
            let mut count = lock(&self.count);
            *count += 1;
            *count
        };
        self.remove(|c| c.shared.id == id);
        lock(&self.current).push(Current {
            number,
            shared: Shared {
                id,
                connected: false,
                paused: false,
                there: None,
                status: "Connecting",
            },
            started_here,
            requests: None,
            is_stopping: false,
            task: None,
        });
        let mice = self.clone();
        let work = work(number);
        let task = tokio::spawn(async move {
            work.await;
            lock(&mice.current).retain(|c| c.number != number);
            (mice.tell)(News::Changed);
        });
        if let Some(current) = lock(&self.current).iter_mut().find(|c| c.number == number) {
            current.task = Some(task);
        }
    }

    /// Shares the mouse with a device and connects again whenever that is lost. `connect` is
    /// called for each attempt, and `place` tells where this device stands then. Call it inside a
    /// Tokio runtime.
    pub fn start<F>(
        self: &Arc<Self>,
        id: DeviceId,
        connect: impl Fn() -> F + Send + 'static,
        place: impl Fn() -> mouse::Side + Send + 'static,
        options: impl Fn() -> (Options, bool) + Clone + Send + Sync + 'static,
    ) where
        F: Future<Output = net::Result<net::Mouse>> + Send,
    {
        let mice = self.clone();
        self.begin(id, true, move |number| async move {
            loop {
                let mut status = "Waiting for the other device";
                match connect().await {
                    Ok(link) => {
                        let end = mice
                            .serve(number, link, Some(place()), Role::Viewer, options.clone())
                            .await;
                        match end {
                            End::Stopped => return mice.stopped(number),
                            End::Failed(error) => {
                                let why =
                                    format!("Windows does not let the mouse be shared: {error}");
                                return (mice.tell)(News::Over(id, Some(why)));
                            }
                            End::Lost => {}
                        }
                    }
                    Err(error @ (Error::TooOld | Error::NotPaired)) => {
                        let why = format!("The mouse is not shared: {error}.");
                        return (mice.tell)(News::Over(id, Some(why)));
                    }
                    Err(Error::NoMouse) => status = "The other device does not allow it now",
                    Err(_) => {}
                }
                mice.change(number, |current| current.shared.status = status);
                sleep(RETRY_INTERVAL).await;
            }
        });
    }

    /// Lets a paired device share its mouse with this one, whose id is `own`. `options` returns
    /// `None` if the user does not allow that. Call it inside a Tokio runtime.
    pub fn accept(
        self: &Arc<Self>,
        link: net::Mouse,
        own: DeviceId,
        options: impl Fn() -> Option<(Options, bool)> + Clone + Send + Sync + 'static,
    ) {
        let id = link.device.id;
        let is_busy = lock(&self.current).iter().any(|c| {
            // If both have started it, both must keep the same one of the two connections.
            let is_ours_better = c.started_here && own.to_string() < id.to_string();
            c.shared.connected && (c.shared.id != id || is_ours_better)
        });
        let Some(first) = options().filter(|_| !is_busy) else {
            return link.refuse();
        };
        let mice = self.clone();
        self.begin(id, false, move |number| async move {
            let options = move || options().unwrap_or(first);
            let end = mice.serve(number, link, None, Role::Host, options).await;
            if let End::Stopped = end {
                mice.stopped(number);
            }
        });
    }

    /// `options` also says whether to share the clipboard.
    async fn serve(
        self: &Arc<Self>,
        number: u64,
        link: net::Mouse,
        place: Option<mouse::Side>,
        role: Role,
        options: impl Fn() -> (Options, bool) + Send,
    ) -> End {
        let id = link.device.id;
        let (sender, requests) = unbounded_channel();
        self.change(number, |current| {
            current.requests = Some(sender);
            current.shared.connected = true;
        });
        let clipboard = options().1.then(|| match &self.helper {
            Some(helper) => clipboard::start_through(&link.connection, role, false, helper),
            None => clipboard::start(&link.connection, role, false),
        });
        let has_clipboard = clipboard.is_some();
        let placed = Mutex::new(place);
        let end = mouse::run(
            &self.table,
            link,
            place,
            || {
                let (options, clipboard) = options();
                let files = options.files && clipboard && has_clipboard;
                Options { files, ..options }
            },
            requests,
            |now| {
                self.change(number, |current| {
                    current.shared.paused = now.paused;
                    current.shared.there = now.there;
                });
                if let Some(side) = now.side
                    && lock(&placed).replace(side) != Some(side)
                {
                    (self.tell)(News::Placed(id, side));
                }
            },
        )
        .await;
        if let Some(clipboard) = clipboard {
            clipboard.stop().await;
        }
        self.change(number, |current| {
            current.requests = None;
            current.shared.connected = false;
            current.shared.paused = false;
            current.shared.there = None;
        });
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(digit: &str) -> DeviceId {
        digit.repeat(64).parse().unwrap()
    }

    fn options() -> (Options, bool) {
        let options = Options {
            push: true,
            stay_in_games: true,
            files: false,
            pads: false,
        };
        (options, false)
    }

    #[tokio::test]
    async fn what_cannot_work_is_given_up_and_the_rest_tried_again() {
        let over = Arc::new(Mutex::new(None));
        let mice = Mice::new(
            {
                let over = over.clone();
                move |news| {
                    if let News::Over(_, why) = news {
                        *lock(&over) = why;
                    }
                }
            },
            None,
        );
        let old = || async { Err(Error::TooOld) };
        mice.start(id("a"), old, || mouse::Side::Right, options);
        assert_eq!(mice.all().len(), 1);
        while !mice.all().is_empty() {
            tokio::task::yield_now().await;
        }
        assert!(lock(&over).take().is_some_and(|why| why.contains("older")));

        let away = || async { Err(Error::Unreachable) };
        for one in ["a", "b", "a"] {
            mice.start(id(one), away, || mouse::Side::Right, options);
        }
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        let all = mice.all();
        assert_eq!(
            all.iter().map(|m| m.id).collect::<Vec<_>>(),
            [id("b"), id("a")]
        );
        assert!(
            all.iter()
                .all(|m| !m.connected && m.status.starts_with("Waiting"))
        );
        assert!(!mice.ask(None, Request::Pause(true)));
        mice.stop(Some(id("a")));
        assert_eq!(mice.all().len(), 1);
        mice.stop(None);
        assert_eq!(mice.all(), []);
        assert_eq!(*lock(&over), None);
    }
}
