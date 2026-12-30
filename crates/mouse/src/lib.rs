//! One mouse and keyboard for paired computers. The pointer leaves one desktop at the edge and
//! arrives on the other, and the keyboard goes along. No picture is sent.
//!
//! Several others may stand around one computer, one at each side. See [`desk`].
//!
//! Nothing here logs or stores what is typed.

mod desk;
mod field;
mod hands;
mod layout;
mod pads;

pub use proto::mouse::Side;

use desk::{Desk, Order, lock};
use net::Mouse;
use pads::Guests;
use proto::mouse::Message;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{interval, timeout};

/// Often enough to notice soon that the other computer is gone: our hands may be working there.
const ALIVE_INTERVAL: Duration = Duration::from_millis(300);
const SILENCE_LIMIT: Duration = Duration::from_millis(2000);
/// Messages that go out together.
const BATCH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Cross only after a push against the edge, not at the first touch.
    pub push: bool,
    /// Do not leave a game that fills the screen.
    pub stay_in_games: bool,
    /// Files that are dragged against the edge can be let go there, and pasted on the other
    /// computer. Needs a shared clipboard.
    pub files: bool,
    /// Gamepads go along with the mouse.
    pub pads: bool,
}

/// How it is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    pub paused: bool,
    /// Whether the mouse is on the other computer. `None` until it crosses for the first time,
    /// when each still has its own.
    pub there: Option<bool>,
    /// Where this computer stands, seen from the other one.
    pub side: Option<Side>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Pause(bool),
    /// This computer now stands at this side of the other one.
    Place(Side),
    Stop,
}

#[derive(Debug)]
pub enum End {
    /// Someone at one of the two computers wants no more of it.
    Stopped,
    /// The connection broke.
    Lost,
    /// Windows does not let us watch the mouse.
    Failed(windows::core::Error),
}

/// The threads. Gives the mouse back to this computer when dropped.
struct Threads {
    desk: Arc<Desk>,
    hands: u32,
    ended: Arc<AtomicBool>,
    all: Vec<JoinHandle<()>>,
}

impl Threads {
    fn start(desk: &Arc<Desk>, orders: Receiver<Order>) -> windows::core::Result<Self> {
        let (ready, is_ready) = std::sync::mpsc::channel();
        let hands = std::thread::Builder::new().name("hands".into()).spawn({
            let desk = desk.clone();
            move || hands::run(desk, &ready)
        })?;
        let thread = is_ready
            .recv()
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::Other))??;
        let mut threads = Self {
            desk: desk.clone(),
            hands: thread,
            ended: Arc::default(),
            all: vec![hands],
        };
        let apply = std::thread::Builder::new().name("other hands".into());
        threads.all.push(apply.spawn({
            let desk = desk.clone();
            move || desk::apply(&desk, &orders)
        })?);
        let pads = std::thread::Builder::new().name("own gamepads".into());
        threads.all.push(pads.spawn({
            let (desk, ended) = (desk.clone(), threads.ended.clone());
            move || pads::watch(&desk, &ended)
        })?);
        Ok(threads)
    }
}

impl Drop for Threads {
    fn drop(&mut self) {
        self.desk.order(Order::End);
        self.ended.store(true, Relaxed);
        hands::end(self.hands);
        for thread in self.all.drain(..) {
            let _ = thread.join();
        }
    }
}

/// What everybody who shares the mouse of this computer has in common. It works only while there is
/// somebody.
#[derive(Default)]
pub struct Table(Mutex<Weak<Threads>>);

impl Table {
    fn sit_down(&self) -> windows::core::Result<Arc<Threads>> {
        let mut table = lock(&self.0);
        if let Some(threads) = table.upgrade() {
            return Ok(threads);
        }
        let (desk, orders) = Desk::new();
        // Starting and ending take a few milliseconds.
        let threads = Arc::new(Threads::start(&desk, orders)?);
        *table = Arc::downgrade(&threads);
        Ok(threads)
    }
}

/// The place of one other computer, which is free again afterwards.
struct Seat {
    threads: Option<Arc<Threads>>,
    number: u32,
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(threads) = &self.threads {
            threads.desk.leave(self.number);
        }
    }
}

/// Shares the mouse until one side ends it or the connection breaks.
///
/// `place` says where this computer stands, seen from the other one. Only the side that connects
/// has to know. `options` is asked again and again, so that a change counts at once. Dropping the
/// future ends it as well.
pub async fn run(
    table: &Table,
    link: Mouse,
    place: Option<Side>,
    options: impl Fn() -> Options,
    mut requests: UnboundedReceiver<Request>,
    tell: impl Fn(Now),
) -> End {
    let connection = link.connection.clone();
    // Whatever happens below, the other side must not wait for the silence.
    let _close = CloseOnDrop(connection.clone());
    let (to_other, mut outgoing) = unbounded_channel();
    let threads = match table.sit_down() {
        Ok(threads) => threads,
        Err(error) => return End::Failed(error),
    };
    let desk = threads.desk.clone();
    let name = link.device.name.clone();
    let alive = to_other.clone();
    let number = desk.join(name, options(), to_other, Some(connection.clone()));
    let mut seat = Seat {
        threads: Some(threads),
        number,
    };
    let mut news = desk.news();
    let mut guests = Guests::new(connection.clone());
    let put = |side: Side| desk.place(number, side.opposite(), true);
    if let Some(side) = place {
        put(side);
    }
    let (mut to_peer, from_peer) = link.stream;
    // Reading a message must not be cut short, so it gets its own task.
    let (forward, mut incoming) = unbounded_channel();
    let reader = AbortOnDrop(tokio::spawn(read(from_peer, forward)));
    let mut beat = interval(ALIVE_INTERVAL);
    let mut told = None;
    let mut batch = Vec::with_capacity(BATCH);
    let mut bytes = Vec::with_capacity(BATCH * Message::LEN);
    let end = loop {
        let now = desk.now(number);
        if told != Some(now) {
            told = Some(now);
            tell(now);
        }
        tokio::select! {
            biased;
            count = outgoing.recv_many(&mut batch, BATCH) => {
                if count == 0 {
                    break End::Lost;
                }
                bytes.clear();
                let mut all = batch.drain(..);
                let mut last = all.next();
                for next in all {
                    match last.and_then(|last: Message| last.joined(next)) {
                        Some(both) => last = Some(both),
                        None => {
                            bytes.extend(last.map(|last| last.encode()).into_iter().flatten());
                            last = Some(next);
                        }
                    }
                }
                bytes.extend(last.map(|last| last.encode()).into_iter().flatten());
                if !matches!(timeout(SILENCE_LIMIT, to_peer.write_all(&bytes)).await, Ok(Ok(()))) {
                    break ended(&connection);
                }
            }
            message = incoming.recv() => match message {
                Some(message) => desk.order(Order::Do(number, message)),
                None => break ended(&connection),
            },
            Ok(()) = news.changed() => {}
            Ok(packet) = connection.read_datagram() => {
                if let Some(motors) = guests.hear(&packet, options().pads) {
                    desk.motors_are(number, motors);
                }
            }
            request = requests.recv() => match request {
                Some(Request::Pause(paused)) => desk.pause(paused, None),
                Some(Request::Place(side)) => put(side),
                Some(Request::Stop) | None => {
                    connection.close(STOPPED.into(), b"");
                    break End::Stopped;
                }
            },
            _ = beat.tick() => {
                let _ = alive.send(Message::Alive);
                guests.look();
                desk.options_are(number, options());
            }
        }
    };
    drop(reader);
    desk.leave(number);
    let threads = seat.threads.take();
    let _ = tokio::task::spawn_blocking(move || drop((guests, threads))).await;
    end
}

/// What a connection is closed with when a person has ended the sharing.
const STOPPED: u32 = 0;
/// It may be tried again.
const BROKEN: u32 = 100;

fn ended(connection: &net::Connection) -> End {
    match connection.close_reason() {
        Some(net::ConnectionError::ApplicationClosed(close))
            if close.error_code == STOPPED.into() =>
        {
            End::Stopped
        }
        _ => End::Lost,
    }
}

async fn read(mut stream: net::RecvStream, forward: UnboundedSender<Message>) {
    let mut bytes = [0; Message::LEN];
    // The other side is paired, but nonsense from it still ends this.
    while let Ok(Ok(())) = timeout(SILENCE_LIMIT, stream.read_exact(&mut bytes)).await {
        let Ok(message) = Message::parse(&bytes) else {
            return;
        };
        if forward.send(message).is_err() {
            return;
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Without effect if the connection is closed already.
struct CloseOnDrop(net::Connection);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close(BROKEN.into(), b"");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_share_the_same_threads_which_end_with_the_last() {
        let table = Table::default();
        let one = table.sit_down().unwrap();
        let two = table.sit_down().unwrap();
        assert!(Arc::ptr_eq(&one, &two));
        let old = Arc::downgrade(&one.desk);
        drop(one);
        assert!(old.upgrade().is_some());
        drop(two);
        assert!(old.upgrade().is_none(), "a thread still runs");
        assert!(table.sit_down().is_ok());
    }
}
