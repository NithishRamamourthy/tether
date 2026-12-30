//! The clipboard's part of a session's connection. Knows nothing about Windows' clipboard.

use crate::files::Listing;
use crate::pace::Pace;
use crate::wire::{
    Format, Formats, Hello, MAX_CONTENT, MAX_LISTING, Offer, Reply, Request, Wanted, encode_listing,
};
use crate::{Error, Result};
use net::media::Role;
use net::{Connection, RecvStream, SendStream};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{
    Receiver, Sender, UnboundedReceiver, UnboundedSender, channel, unbounded_channel,
};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{sleep, timeout};

const CHUNK: usize = 64 * 1024;
/// What is sent at once. Longer pieces would themselves hold up a slow network.
pub(crate) const PIECE: usize = 16 * 1024;
/// Chunks that wait for the program that pastes.
const MAX_WAITING: usize = 8;
/// Without a sign of life for this long, a paste fails. The other side's disk may be asleep.
const STALL_LIMIT: Duration = Duration::from_secs(15);
/// Walking through many folders takes longer.
const LISTING_LIMIT: Duration = Duration::from_secs(30);
/// Requests that are answered at the same time.
const MAX_REQUESTS: usize = 16;
/// Each paste makes a new listing. Older ones are for pastes that are still going on.
const MAX_LISTINGS: usize = 4;
/// A paste may pause this long between two files, for example to ask about replacing one, and
/// still finish after something else was copied.
const PAUSE_LIMIT: Duration = Duration::from_secs(60);
/// Pastes of older copies that may finish at the same time.
const MAX_ENDING: usize = 4;

pub type Reader = Arc<dyn Fn(Format) -> Result<Vec<u8>> + Send + Sync>;

pub type Finish = Arc<dyn Fn(&[PathBuf]) + Send + Sync>;

/// What was copied on this machine.
pub struct Copied {
    pub formats: Formats,
    /// The text, if it is short.
    pub text: Option<Vec<u8>>,
    pub files: Vec<PathBuf>,
    /// What to do with the files here once all have arrived there, if they were cut and not copied.
    pub cut: Option<Finish>,
    /// Reads the content, or fails if it is no longer there.
    pub read: Reader,
}

/// What was copied on the other machine. Without formats, there is nothing to paste any more.
#[derive(Clone)]
pub struct Offered {
    pub offer: Offer,
    pub remote: Remote,
}

/// Brings content over. Fails, and never waits, once the connection is gone.
#[derive(Clone)]
pub struct Remote(UnboundedSender<Job>);

struct Job {
    request: Request,
    pieces: Sender<Piece>,
}

enum Piece {
    Size(u64),
    Data(Vec<u8>),
    Failed(Error),
}

impl Remote {
    pub fn fetch(&self, offer: u64, wanted: Wanted) -> Download {
        let (pieces, receiver) = channel(MAX_WAITING);
        let request = Request { offer, wanted };
        // If nobody is there to take it, `receiver` reports that.
        let _ = self.0.send(Job { request, pieces });
        Download {
            pieces: receiver,
            left: None,
            data: Vec::new(),
            used: 0,
        }
    }
}

/// Content on its way. Dropping it cancels the transfer. Not for use in asynchronous code.
pub struct Download {
    pieces: Receiver<Piece>,
    left: Option<u64>,
    data: Vec<u8>,
    used: usize,
}

impl Download {
    /// How much is still to come. Waits for the other side's answer.
    pub fn left(&mut self) -> Result<u64> {
        if let Some(left) = self.left {
            return Ok(left);
        }
        match self.pieces.blocking_recv() {
            Some(Piece::Size(size)) => {
                self.left = Some(size);
                Ok(size)
            }
            Some(Piece::Failed(error)) => Err(error),
            Some(Piece::Data(_)) => Err(Error::Protocol),
            None => Err(Error::Lost),
        }
    }

    /// Fills `out`, except at the end. Returns how much it wrote.
    pub fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut done = 0;
        while done < out.len() {
            let left = self.left()?;
            if left == 0 {
                break;
            }
            if self.used == self.data.len() {
                match self.pieces.blocking_recv() {
                    Some(Piece::Data(data)) if data.len() as u64 <= left => self.data = data,
                    Some(Piece::Failed(error)) => return Err(error),
                    Some(_) => return Err(Error::Protocol),
                    None => return Err(Error::Lost),
                }
                self.used = 0;
            }
            let len = (self.data.len() - self.used).min(out.len() - done);
            out[done..done + len].copy_from_slice(&self.data[self.used..self.used + len]);
            self.used += len;
            done += len;
            self.left = Some(left - len as u64);
        }
        Ok(done)
    }

    pub fn read_all(mut self, limit: u64) -> Result<Vec<u8>> {
        let size = self.left()?;
        if size > limit {
            return Err(Error::TooBig);
        }
        let mut all = Vec::new();
        let mut chunk = vec![0; CHUNK];
        // Grows with what really arrives, whatever size was promised.
        loop {
            match self.read(&mut chunk)? {
                0 => return Ok(all),
                len => all.extend_from_slice(&chunk[..len]),
            }
        }
    }
}

/// One copy on this machine.
struct Source {
    id: u64,
    copied: Copied,
    listings: Mutex<Listings>,
    /// When a paste of its files last asked for something.
    used: Mutex<Option<Instant>>,
}

impl Source {
    fn listing(&self, number: u32) -> Option<Arc<Listing>> {
        let listings = lock(&self.listings);
        let mut recent = listings.recent.iter();
        recent.find(|l| l.number == number).cloned()
    }

    fn touch(&self) {
        *lock(&self.used) = Some(Instant::now());
    }

    /// `self` is held by whoever keeps it, and by each request that is being answered.
    fn is_being_pasted(self: &Arc<Self>) -> bool {
        lock(&self.used).is_some_and(|at| Arc::strong_count(self) > 1 || at.elapsed() < PAUSE_LIMIT)
    }
}

/// What the other side may ask for: the newest copy on this machine. Of an older one, only the
/// files that a paste has already listed, for as long as that paste goes on.
#[derive(Default)]
struct Served {
    newest: Option<Arc<Source>>,
    ending: VecDeque<Arc<Source>>,
}

impl Served {
    fn replace(&mut self, new: Option<Arc<Source>>) {
        self.ending.retain(Source::is_being_pasted);
        let old = std::mem::replace(&mut self.newest, new);
        self.ending.extend(old.filter(Source::is_being_pasted));
        if self.ending.len() > MAX_ENDING {
            self.ending.pop_front();
        }
    }

    fn find(&mut self, request: &Request) -> Option<Arc<Source>> {
        self.ending.retain(Source::is_being_pasted);
        let ending = self
            .ending
            .iter()
            .filter(|_| matches!(request.wanted, Wanted::File { .. }));
        let source = self
            .newest
            .iter()
            .chain(ending)
            .find(|source| source.id == request.offer)?;
        if !matches!(request.wanted, Wanted::Content(_)) {
            source.touch();
        }
        Some(source.clone())
    }
}

#[derive(Default)]
struct Listings {
    made: u32,
    recent: VecDeque<Arc<Listing>>,
}

type Current = Arc<Mutex<Served>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs until the connection ends.
///
/// `copies` brings what is copied on this machine, and first what already was. `show` is called
/// with what is copied on the other one.
pub async fn run(
    connection: Connection,
    role: Role,
    allow: Hello,
    mut copies: UnboundedReceiver<Copied>,
    show: impl Fn(Offered),
) -> Result<()> {
    let (mut to_peer, mut from_peer) = match role {
        Role::Viewer => connection.open_bi().await?,
        Role::Host => connection.accept_bi().await?,
    };
    to_peer.write_all(&allow.encode()).await?;
    let mut hello = [0; Hello::LEN];
    // Forever, if the other side has turned this off.
    from_peer.read_exact(&mut hello).await?;
    let peer = Hello::parse(hello)?;
    let sends = allow.sends && peer.receives;
    let receives = allow.receives && peer.sends;

    // Everything ends when this is dropped.
    let mut tasks = JoinSet::new();
    let current = Current::default();
    if sends {
        tasks.spawn(serve(connection.clone(), current.clone()));
    }
    let (forward, mut offers) = channel(4);
    // Reading must not be cut short, so it gets its own task.
    tasks.spawn(async move {
        while let Ok(offer) = read_offer(&mut from_peer).await {
            if forward.send(offer).await.is_err() {
                break;
            }
        }
    });
    let (remote, mut jobs) = unbounded_channel();
    let remote = Remote(remote);

    let mut announcer = Announcer {
        to_peer,
        current: current.clone(),
        next_id: 1,
        peer_has_it: false,
    };
    // Both sides may hold something when the session starts. What the viewer has wins, since
    // that is where the user is. What came from the other side does not count: if the connection
    // broke, that side still has it, and offers it again.
    let mut viewer_first = role == Role::Host && receives;
    let mut held = None;
    loop {
        tokio::select! {
            _ = connection.closed() => return Ok(()),
            copied = copies.recv() => {
                let Some(copied) = copied else { return Ok(()) };
                if !sends {
                    continue;
                }
                if viewer_first {
                    held = Some(copied);
                } else {
                    announcer.announce(copied).await?;
                }
            }
            offer = offers.recv() => {
                let Some(offer) = offer else { return Err(Error::Protocol) };
                if !receives {
                    continue;
                }
                let empty = offer.formats.is_empty();
                if empty {
                    announcer.peer_has_it = false;
                } else {
                    // It takes the place of what was copied here.
                    lock(&current).replace(None);
                }
                show(Offered { offer, remote: remote.clone() });
                if std::mem::take(&mut viewer_first)
                    && let Some(copied) = held.take()
                    && empty
                {
                    announcer.announce(copied).await?;
                }
            }
            Some(job) = jobs.recv() => {
                tasks.spawn(download(connection.clone(), job));
            }
            Some(_) = tasks.join_next() => {}
        }
    }
}

struct Announcer {
    to_peer: SendStream,
    current: Current,
    next_id: u64,
    peer_has_it: bool,
}

impl Announcer {
    async fn announce(&mut self, copied: Copied) -> Result<()> {
        let same =
            |source: &Arc<Source>| !copied.files.is_empty() && source.copied.files == copied.files;
        // Windows also reports a change when a program fetches the content. That must not disturb
        // a paste. The files are listed anew for each paste, so nothing gets old.
        if self.peer_has_it && lock(&self.current).newest.as_ref().is_some_and(same) {
            return Ok(());
        }
        let offer = Offer {
            id: self.next_id,
            formats: copied.formats,
            text: copied.text.clone(),
        };
        self.next_id += 1;
        self.peer_has_it = true;
        let source = (!offer.formats.is_empty()).then(|| {
            Arc::new(Source {
                id: offer.id,
                copied,
                listings: Mutex::default(),
                used: Mutex::default(),
            })
        });
        lock(&self.current).replace(source);
        let bytes = offer.encode();
        self.to_peer
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .await?;
        Ok(self.to_peer.write_all(&bytes).await?)
    }
}

async fn read_offer(stream: &mut RecvStream) -> Result<Offer> {
    let mut len = [0; 4];
    stream.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > Offer::MAX_LEN {
        return Err(Error::Protocol);
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await?;
    Offer::parse(&bytes)
}

// The side that pastes.

async fn download(connection: Connection, job: Job) {
    let Job { request, pieces } = job;
    let result = tokio::select! {
        result = fetch(&connection, request, &pieces) => result,
        // Cancelled. Dropping the stream tells the other side.
        () = pieces.closed() => return,
    };
    if let Err(error) = result {
        let _ = pieces.send(Piece::Failed(error)).await;
    }
}

async fn fetch(connection: &Connection, request: Request, pieces: &Sender<Piece>) -> Result<()> {
    let limit = match request.wanted {
        Wanted::Listing => LISTING_LIMIT,
        _ => STALL_LIMIT,
    };
    let ask = async {
        let (mut send, mut receive) = connection.open_bi().await?;
        send.write_all(&request.encode()).await?;
        let _ = send.finish();
        let mut reply = [0; Reply::LEN];
        receive.read_exact(&mut reply).await?;
        Ok::<_, Error>((Reply::parse(reply)?.0?, receive))
    };
    let (mut left, mut receive) = timeout(limit, ask).await.map_err(|_| Error::Lost)??;
    // The program may be gone already.
    let gone = |_| Error::Gone;
    pieces.send(Piece::Size(left)).await.map_err(gone)?;
    while left > 0 {
        let mut data = vec![0; CHUNK.min(usize::try_from(left).unwrap_or(CHUNK))];
        let len = timeout(STALL_LIMIT, receive.read(&mut data))
            .await
            .map_err(|_| Error::Lost)??
            .ok_or(Error::Failed)?;
        data.truncate(len);
        left -= len as u64;
        // Waits for as long as the program wants, for example if the user has paused it.
        pieces.send(Piece::Data(data)).await.map_err(gone)?;
    }
    Ok(())
}

// The side that was copied from.

async fn serve(connection: Connection, current: Current) {
    let places = Arc::new(Semaphore::new(MAX_REQUESTS));
    let pace = Arc::new(Pace::new(connection.rtt(), Instant::now()));
    let mut requests = JoinSet::new();
    loop {
        let Ok(place) = places.clone().acquire_owned().await else {
            return;
        };
        let Ok((send, receive)) = connection.accept_bi().await else {
            return;
        };
        while requests.try_join_next().is_some() {}
        let (connection, current, pace) = (connection.clone(), current.clone(), pace.clone());
        requests.spawn(async move {
            let _place = place;
            let mut to_peer = Upload {
                stream: send,
                connection,
                pace,
            };
            if answer(receive, &current, &mut to_peer).await.is_err() {
                // Half of the content must not look like all of it.
                let _ = to_peer.stream.reset(1u32.into());
            }
        });
    }
}

struct Upload {
    stream: SendStream,
    connection: Connection,
    pace: Arc<Pace>,
}

impl Upload {
    async fn reply(&mut self, reply: Result<u64>) -> Result<()> {
        Ok(self.stream.write_all(&Reply(reply).encode()).await?)
    }

    async fn data(&mut self, data: &[u8]) -> Result<()> {
        for piece in data.chunks(PIECE) {
            let round_trip = self.connection.rtt();
            let (wait, window) = self.pace.book(piece.len(), round_trip, Instant::now());
            self.connection.set_send_window(window);
            if !wait.is_zero() {
                sleep(wait).await;
            }
            self.stream.write_all(piece).await?;
        }
        Ok(())
    }
}

enum Content {
    Memory(Vec<u8>),
    File(File, u64),
}

async fn answer(mut receive: RecvStream, current: &Current, to_peer: &mut Upload) -> Result<()> {
    // Everything else on this connection goes first.
    let _ = to_peer.stream.set_priority(-1);
    let mut request = [0; Request::LEN];
    timeout(STALL_LIMIT, receive.read_exact(&mut request))
        .await
        .map_err(|_| Error::Lost)??;
    let request = Request::parse(request)?;
    // Held until the end, which shows that a paste is going on.
    let source = lock(current).find(&request);
    let content = match source.clone() {
        Some(source) => blocking(move || find(&source, request.wanted)).await,
        None => Err(Error::Gone),
    };
    match content {
        Err(error) => to_peer.reply(Err(error)).await?,
        Ok(Content::Memory(bytes)) => {
            to_peer.reply(Ok(bytes.len() as u64)).await?;
            to_peer.data(&bytes).await?;
        }
        Ok(Content::File(mut file, mut left)) => {
            to_peer.reply(Ok(left)).await?;
            let mut chunk = vec![0; CHUNK];
            while left > 0 {
                chunk.resize(CHUNK.min(usize::try_from(left).unwrap_or(CHUNK)), 0);
                let len;
                (file, chunk, len) = blocking(move || {
                    let len = file.read(&mut chunk)?;
                    Ok((file, chunk, len))
                })
                .await?;
                if len == 0 {
                    // It became shorter.
                    return Err(Error::Failed);
                }
                to_peer.data(&chunk[..len]).await?;
                left -= len as u64;
            }
        }
    }
    if let Some(source) = &source
        && !matches!(request.wanted, Wanted::Content(_))
    {
        source.touch();
    }
    let _ = to_peer.stream.finish();
    if let (Some(source), Wanted::File { listing, index, offset: 0 }) = (source, request.wanted)
        && let Some(finish) = source.copied.cut.clone()
        // Everything has arrived.
        && matches!(to_peer.stream.stopped().await, Ok(None))
        && let Some(listing) = source.listing(listing)
        && listing.is_last(index)
    {
        blocking(move || {
            if listing.is_whole(&source.copied.files) {
                finish(&source.copied.files);
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(work).await.unwrap_or(Err(Error::Failed))
}

fn find(source: &Source, wanted: Wanted) -> Result<Content> {
    let copied = &source.copied;
    match wanted {
        Wanted::Content(format) => {
            if !copied.formats.has(format) {
                return Err(Error::Gone);
            }
            let bytes = (copied.read)(format)?;
            if bytes.len() as u64 > MAX_CONTENT {
                return Err(Error::TooBig);
            }
            Ok(Content::Memory(bytes))
        }
        Wanted::Listing => {
            if copied.files.is_empty() {
                return Err(Error::Gone);
            }
            let number = {
                let mut listings = lock(&source.listings);
                listings.made += 1;
                listings.made
            };
            let listing = Listing::make(number, &copied.files)?;
            let bytes = encode_listing(number, &listing.entries)?;
            debug_assert!(bytes.len() as u64 <= MAX_LISTING);
            let mut listings = lock(&source.listings);
            listings.recent.push_back(Arc::new(listing));
            if listings.recent.len() > MAX_LISTINGS {
                listings.recent.pop_front();
            }
            Ok(Content::Memory(bytes))
        }
        Wanted::File {
            listing,
            index,
            offset,
        } => {
            let listing = source.listing(listing);
            let (file, size) = listing.ok_or(Error::Gone)?.open(index, offset)?;
            Ok(Content::File(file, size))
        }
    }
}
