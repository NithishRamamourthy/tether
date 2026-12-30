//! The shared mouse of this computer, for the window and the service's agent alike. There is one
//! at a time, whichever side has started it.

use mouse::{End, Options, Request};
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
    /// Whether the mouse is on the other device. `None` until it has crossed once.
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
    /// [`Mice::now`] has changed.
    Changed,
    /// The other device has said where this one stands.
    Placed(DeviceId, mouse::Side),
    /// A person has ended it at the other device, or it cannot work at all, for this reason. So it
    /// should not start by itself.
    Over(Option<String>),
}

pub struct Mice {
    current: Mutex<Option<Current>>,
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
            count: Mutex::default(),
            tell: Box::new(tell),
            helper,
        })
    }

    pub fn now(&self) -> Option<Shared> {
        lock(&self.current).as_ref().map(|c| c.shared.clone())
    }

    /// Returns whether there is one to ask.
    pub fn ask(&self, request: Request) -> bool {
        let current = lock(&self.current);
        let requests = current.as_ref().and_then(|c| c.requests.as_ref());
        requests.is_some_and(|requests| requests.send(request).is_ok())
    }

    /// Ends it. The other device hears that this is no accident.
    pub fn stop(&self) {
        if let Some(current) = lock(&self.current).as_mut() {
            current.is_stopping = true;
        }
        if !self.ask(Request::Stop) {
            self.give_up();
        }
    }

    /// Ends it as if the connection had broken.
    pub fn give_up(&self) {
        let old = lock(&self.current).take();
        if let Some(task) = old.and_then(|old| old.task) {
            task.abort();
        }
        (self.tell)(News::Changed);
    }

    fn stopped(&self, number: u64) {
        let by_us = {
            let current = lock(&self.current);
            let current = current.as_ref().filter(|c| c.number == number);
            current.is_none_or(|c| c.is_stopping)
        };
        if !by_us {
            (self.tell)(News::Over(None));
        }
    }

    fn change(&self, number: u64, change: impl FnOnce(&mut Current)) {
        if let Some(current) = lock(&self.current).as_mut().filter(|c| c.number == number) {
            change(current);
        }
        (self.tell)(News::Changed);
    }

    /// Puts a new one in the place of the old one, which ends.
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
        let new = Current {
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
        };
        let old = lock(&self.current).replace(new);
        if let Some(task) = old.and_then(|old| old.task) {
            task.abort();
        }
        let mice = self.clone();
        let work = work(number);
        let task = tokio::spawn(async move {
            work.await;
            let mut current = lock(&mice.current);
            if current.as_ref().is_some_and(|c| c.number == number) {
                *current = None;
            }
            drop(current);
            (mice.tell)(News::Changed);
        });
        if let Some(current) = lock(&self.current).as_mut().filter(|c| c.number == number) {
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
                                return (mice.tell)(News::Over(Some(why)));
                            }
                            End::Lost => {}
                        }
                    }
                    Err(error @ (Error::TooOld | Error::NotPaired)) => {
                        let why = format!("The mouse is not shared: {error}.");
                        return (mice.tell)(News::Over(Some(why)));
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
        let is_busy = lock(&self.current).as_ref().is_some_and(|c| {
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
        let placed = Mutex::new(place);
        let end = mouse::run(
            link,
            place,
            || options().0,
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
                    if let News::Over(why) = news {
                        *lock(&over) = why;
                    }
                }
            },
            None,
        );
        let old = || async { Err(Error::TooOld) };
        mice.start(id("a"), old, || mouse::Side::Right, options);
        assert_eq!(mice.now().map(|now| now.id), Some(id("a")));
        while mice.now().is_some() {
            tokio::task::yield_now().await;
        }
        assert!(lock(&over).take().is_some_and(|why| why.contains("older")));

        let away = || async { Err(Error::Unreachable) };
        mice.start(id("a"), away, || mouse::Side::Right, options);
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        let now = mice.now().unwrap();
        assert!(!now.connected && now.status.starts_with("Waiting"));
        assert!(!mice.ask(Request::Pause(true)));
        mice.stop();
        assert_eq!(mice.now(), None);
        assert_eq!(*lock(&over), None);
    }
}
