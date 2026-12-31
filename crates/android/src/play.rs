//! One device being shown, over as many connections as it takes.

use crate::app::{ASLEEP, App, News, Reach, list};
use crate::{lock, sound, video};
use clipboard::{Content, Plain};
use ndk::native_window::NativeWindow;
use net::media::Role;
use net::{DeviceId, Error, Node, Session, control};
use proto::wire::{
    AudioPacket, Control, CursorShape, CursorState, InputEvent, PadChange, Start, VideoCodec,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use stream::assembler::Frame;
use stream::clock::{self, Ns};
use stream::handoff::Handoff;
use stream::phase::Phase;
use stream::sound::Sound;
use stream::typing::{self, By};
use stream::{Link, Sink, link};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task;
use tokio::time::{interval, sleep, timeout};

const START_LIMIT: Duration = Duration::from_secs(5);
/// Long enough for a person to come to the host and answer.
const PREPARE_LIMIT: Duration = Duration::from_secs(180);
/// The host answers 40 times a second, so this long without a word means it is gone.
const SILENCE_LIMIT: Duration = Duration::from_millis(2500);
const RETRY_INTERVAL: Duration = Duration::from_millis(500);
const LOOK_LIMIT: Duration = Duration::from_secs(3);
/// Twice as many as the host remembers.
const MAX_SHAPES: usize = 128;

/// What the user chose, and what the device can do.
pub struct Wishes {
    pub codec: VideoCodec,
    /// The name of the decoder that Kotlin picked.
    pub decoder: String,
    pub max_fps: u16,
    /// Zero lets the host decide.
    pub max_mbps: u16,
    pub audio: bool,
    /// Extend the host's desktop onto a new display of this size, and show that.
    pub second_monitor: Option<(u16, u16)>,
    /// Let the host's display have this size meanwhile.
    pub match_display: Option<(u16, u16)>,
    /// Share the clipboard. Pictures that are copied on the PC go into this folder.
    pub clipboard: Option<PathBuf>,
    /// Ask for HDR. The screen and the decoder can do it.
    pub hdr: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Times {
    pub captured: Ns,
    pub received: Ns,
}

/// What one thread does.
type Work = Box<dyn FnOnce(&Arc<Shared>) + Send>;

pub struct Arrived {
    pub frame: Frame,
    pub times: Times,
}

/// Measurements since they were last asked for.
#[derive(Default)]
pub struct Stats {
    underway: VecDeque<(u64, Times)>,
    /// Captured to shown, and received to shown, in milliseconds.
    delays: Vec<(f32, f32)>,
    bytes: usize,
    since: Ns,
}

impl Stats {
    pub fn clear(&mut self) {
        *self = Self {
            since: clock::now(),
            ..Self::default()
        };
    }

    pub fn arrived(&mut self, times: &Times, id: u64, bytes: usize) {
        self.underway.push_back((id, *times));
        if self.underway.len() > 200 {
            self.underway.pop_front();
        }
        self.bytes += bytes;
    }

    pub fn shown(&mut self, id: u64, now: Ns) {
        while let Some(&(first, times)) = self.underway.front()
            && first <= id
        {
            self.underway.pop_front();
            if first == id && times.captured != 0 && self.delays.len() < 2000 {
                let since = |start: Ns| now.saturating_sub(start) as f32 / 1e6;
                self.delays
                    .push((since(times.captured), since(times.received)));
            }
        }
    }

    /// Frames per second, megabits per second, and both median delays.
    fn take(&mut self) -> [f32; 4] {
        let now = clock::now();
        let seconds = (now.saturating_sub(self.since) as f32 / 1e9).max(0.001);
        let median = |mut all: Vec<f32>| {
            all.sort_by(f32::total_cmp);
            all.get(all.len() / 2).copied().unwrap_or(0.0)
        };
        let result = [
            self.delays.len() as f32 / seconds,
            self.bytes as f32 * 8.0 / seconds / 1e6,
            median(self.delays.iter().map(|d| d.0).collect()),
            median(self.delays.iter().map(|d| d.1).collect()),
        ];
        self.delays.clear();
        self.bytes = 0;
        self.since = now;
        result
    }
}

pub struct Shared {
    pub wishes: Wishes,
    pub frames: Handoff<Arrived>,
    pub stats: Mutex<Stats>,
    pub phase: Mutex<Phase>,
    /// What to add to our clock to get Android's. Zero until that is known.
    ahead: AtomicI64,
    /// `None` if the user wants no sound.
    pub sound: Option<Mutex<Sound>>,
    link: Mutex<Option<Arc<Link>>>,
    clipboard: Mutex<Option<Plain>>,
    /// Whether the host of the current session understands text.
    text: AtomicBool,
    cursor: Mutex<CursorState>,
    shapes: Mutex<BTreeMap<u32, CursorShape>>,
    pads: Mutex<[Option<Pad>; InputEvent::PADS]>,
    shown: AtomicBool,
    stopping: AtomicBool,
    stop: Notify,
    /// The user wants to see this display of the PC.
    wanted_display: watch::Sender<u8>,
    /// The user wants to see only the window that is in front there.
    one_window: watch::Sender<bool>,
    /// The user wants to be heard, and the PC can hear.
    speaks: AtomicBool,
    is_heard: AtomicBool,
    /// The PC can show games a PlayStation controller.
    has_playstation: AtomicBool,
    news: News,
}

/// Everything about a gamepad, as XInput has it.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Pad {
    pub buttons: u16,
    pub triggers: (u8, u8),
    pub left: (i16, i16),
    pub right: (i16, i16),
    /// Games should see a PlayStation controller, if the PC can show one.
    pub playstation: bool,
}

impl Pad {
    /// What a PC gets to know that can only show Xbox controllers.
    fn xbox(self) -> Self {
        Self {
            buttons: self.buttons & !PadChange::TOUCHPAD,
            playstation: false,
            ..self
        }
    }
}

impl Shared {
    /// Whether to send the microphone now.
    pub fn speaks(&self) -> bool {
        self.speaks.load(Relaxed) && self.is_heard.load(Relaxed)
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Relaxed)
    }

    pub fn link(&self) -> Option<Arc<Link>> {
        lock(&self.link).clone()
    }

    /// `now` on the clock of `System.nanoTime`.
    pub fn android_time(&self, now: Ns) -> Option<i64> {
        let ahead = self.ahead.load(Relaxed);
        (ahead != 0).then(|| (now as i64).saturating_add(ahead))
    }

    /// Ends everything. Kotlin then closes the picture.
    pub fn fail(&self, reason: &str) {
        self.end();
        self.news.tell(&["ended", reason]);
    }

    fn end(&self) {
        self.stopping.store(true, Relaxed);
        self.stop.notify_waiters();
        self.frames.close();
    }

    /// Tells once per connection that there is something to see.
    pub fn first_picture(&self) {
        if !self.shown.swap(true, Relaxed) {
            self.news.tell(&["shown"]);
        }
    }

    /// Tells the size of the PC's screen.
    pub fn picture_is(&self, (width, height): (u16, u16)) {
        self.news
            .tell(&["size", &width.to_string(), &height.to_string()]);
    }

    /// The host shows a single window, or no longer. Nobody has to ask it for that again.
    fn has_one_window(&self, on: bool) {
        self.one_window.send_if_modified(|wanted| {
            *wanted = on;
            false
        });
    }

    /// Returns what it told.
    fn note(&self, text: &str) -> String {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.news.tell(&["note", &text]);
        text
    }
}

impl Sink for Shared {
    fn frame(&self, frame: Frame, received: Ns) {
        let captured = self
            .link()
            .map_or(0, |link| link.local(frame.header.captured));
        let keyframe = frame.header.keyframe;
        let arrived = Arrived {
            frame,
            times: Times { captured, received },
        };
        if keyframe {
            self.frames.replace(arrived);
        } else {
            self.frames.push(arrived);
        }
    }

    fn waiting(&self) -> usize {
        self.frames.len()
    }

    fn sound(&self, packet: &AudioPacket) {
        if let Some(sound) = &self.sound {
            lock(sound).push(packet);
        }
    }

    fn cursor(&self, cursor: CursorState) {
        *lock(&self.cursor) = cursor;
    }
}

pub struct Play {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    sessions: task::JoinHandle<()>,
}

impl Play {
    pub fn speak(&self, on: bool) {
        self.shared.speaks.store(on, Relaxed);
    }

    /// Offers something to the PC's clipboard. `None` says that there is nothing new here.
    pub fn copy(&self, content: Option<Content>) {
        if let Some(clipboard) = &*lock(&self.shared.clipboard) {
            clipboard.copy(content);
        }
    }

    /// Asks for the window in front, or for the whole screen.
    pub fn show_one_window(&self, on: bool) {
        self.shared.one_window.send_replace(on);
    }

    /// Asks for another display of the PC, by its index.
    pub fn show(&self, display: u8) {
        self.shared.has_one_window(false);
        self.shared.wanted_display.send_replace(display);
    }

    pub fn start(
        app: &App,
        host: DeviceId,
        reach: Reach,
        window: NativeWindow,
        wishes: Wishes,
        news: News,
    ) -> Self {
        let shared = Arc::new(Shared {
            sound: wishes.audio.then(sound::new).flatten().map(Mutex::new),
            wishes,
            frames: Handoff::new(usize::MAX),
            stats: Mutex::default(),
            phase: Mutex::default(),
            ahead: AtomicI64::new(0),
            link: Mutex::default(),
            clipboard: Mutex::default(),
            text: AtomicBool::new(false),
            cursor: Mutex::default(),
            shapes: Mutex::default(),
            pads: Mutex::default(),
            shown: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            stop: Notify::new(),
            wanted_display: watch::Sender::new(0),
            one_window: watch::Sender::new(false),
            speaks: AtomicBool::new(false),
            is_heard: AtomicBool::new(false),
            has_playstation: AtomicBool::new(false),
            news,
        });
        let mut threads = Vec::new();
        let mut spawn = |name: &str, work: Work| {
            let thread = std::thread::Builder::new().name(name.into());
            let started = thread.spawn({
                let shared = shared.clone();
                move || work(&shared)
            });
            match started {
                Ok(thread) => threads.push(thread),
                Err(error) => shared.fail(&error.to_string()),
            }
        };
        spawn("feed", Box::new(move |shared| video::run(shared, &window)));
        if shared.sound.is_some() {
            spawn("sound", Box::new(sound::run));
        }
        // It only sleeps until the user turns the microphone on.
        spawn("microphone", Box::new(sound::speak));
        let work = sessions(shared.clone(), app.node.clone(), host, reach);
        Self {
            sessions: app.runtime.spawn(work),
            shared,
            threads,
        }
    }

    pub fn stop(self, app: &App) {
        self.shared.end();
        for thread in self.threads {
            let _ = thread.join();
        }
        let _ = app
            .runtime
            .block_on(async { timeout(START_LIMIT, self.sessions).await });
    }

    pub fn send(&self, events: &[InputEvent]) {
        if let Some(link) = self.shared.link()
            && !events.is_empty()
        {
            link.inputs(events);
        }
    }

    /// Types `text`. With `shortcut`, a key like Ctrl is held, so the characters must be keys.
    pub fn text(&self, text: &str, shortcut: bool) {
        let by = if shortcut || !self.shared.text.load(Relaxed) {
            By::Keys
        } else {
            By::Text
        };
        let (events, lost) = typing::events(text, by);
        self.send(&events);
        if lost > 0 && !shortcut {
            self.shared
                .note("Update Tether on the PC to type accents and emoji.");
        }
    }

    /// Sends what is new about a gamepad. `None` unplugs it.
    pub fn pad(&self, index: usize, new: Option<Pad>) {
        let mut pads = lock(&self.shared.pads);
        let Some(sent) = pads.get_mut(index) else {
            return;
        };
        let new = new.map(|pad| {
            if pad.playstation && self.shared.has_playstation.load(Relaxed) {
                pad
            } else {
                pad.xbox()
            }
        });
        let mut old = std::mem::replace(sent, new);
        let mut changes = Vec::new();
        // One of the other kind is another controller.
        if let (Some(before), Some(new)) = (old, new)
            && before.playstation != new.playstation
        {
            changes.push(PadChange::Gone);
            old = None;
        }
        match (old, new) {
            (Some(_), None) => changes.push(PadChange::Gone),
            (_, Some(new)) => {
                let before = old.unwrap_or_default();
                if old.is_none() && new.playstation {
                    changes.push(PadChange::PlayStation);
                }
                if old.is_none() || before.buttons != new.buttons {
                    changes.push(PadChange::Buttons(new.buttons));
                }
                if before.triggers != new.triggers {
                    let (left, right) = new.triggers;
                    changes.push(PadChange::Triggers { left, right });
                }
                for (right, was, (x, y)) in [
                    (false, before.left, new.left),
                    (true, before.right, new.right),
                ] {
                    if was != (x, y) {
                        changes.push(PadChange::Stick { right, x, y });
                    }
                }
            }
            (None, None) => {}
        }
        let pad = index as u8;
        let events: Vec<_> = changes
            .into_iter()
            .map(|change| InputEvent::Pad { pad, change })
            .collect();
        // While holding the lock, so that changes leave in order.
        self.send(&events);
    }

    /// Before each picture of this display. It takes new ones at `deadline` and every `period`
    /// nanoseconds before and after. All times are Android's.
    pub fn refreshed(&self, android_now: i64, deadline: i64, period: i64) {
        let now = clock::now();
        let ahead = android_now.saturating_sub(now as i64);
        self.shared.ahead.store(ahead, Relaxed);
        let (Ok(deadline), Ok(period)) = (
            Ns::try_from(deadline.saturating_sub(ahead)),
            Ns::try_from(period),
        ) else {
            return;
        };
        let shift = lock(&self.shared.phase).shift(now, deadline, period);
        if let (Some(shift), Some(link)) = (shift, self.shared.link()) {
            link.shift(shift);
        }
    }

    pub fn cursor(&self) -> CursorState {
        *lock(&self.shared.cursor)
    }

    pub fn shape(&self, id: u32) -> Option<CursorShape> {
        lock(&self.shared.shapes).get(&id).cloned()
    }

    /// See [`Stats::take`]. The last number is the round trip in milliseconds.
    pub fn stats(&self) -> [f32; 5] {
        let [fps, mbps, total, here] = lock(&self.shared.stats).take();
        let round_trip = self
            .shared
            .link()
            .map_or(0.0, |link| lock(&link.clock).round_trip.as_secs_f32() * 1e3);
        [fps, mbps, total, here, round_trip]
    }
}

/// Connects, and connects again whenever the connection is lost.
async fn sessions(shared: Arc<Shared>, node: Node, host: DeviceId, reach: Reach) {
    let mut addresses = Vec::new();
    let mut connected_before = false;
    while !shared.stopping() {
        // The host may have got another address meanwhile. Looking up a name can take long while
        // there is no network, and then the old ones have to do.
        if let Ok(now) = timeout(LOOK_LIMIT, reach.addresses(host)).await
            && !now.is_empty()
        {
            addresses = now;
        }
        let connected = tokio::select! {
            result = node.connect(&addresses, host) => result,
            () = shared.stop.notified() => return,
        };
        let session = match connected {
            Ok(session) => session,
            Err(Error::Unreachable) if !connected_before && reach.can_wake(&node, host) => {
                shared.news.tell(&["waking", &host.to_string()]);
                let woken = tokio::select! {
                    woken = reach.wake(&node, host) => woken,
                    () = shared.stop.notified() => return,
                };
                if !woken {
                    return shared.fail(ASLEEP);
                }
                continue;
            }
            Err(error) if !connected_before || matches!(error, Error::NotPaired) => {
                return shared.fail(&error.to_string());
            }
            Err(_) => {
                sleep(RETRY_INTERVAL).await;
                continue;
            }
        };
        let at = session.connection.remote_address();
        // The app says that it waits for a picture, until it hears of one.
        shared.shown.store(false, Relaxed);
        shared.news.tell(&[
            "connected",
            &host.to_string(),
            &session.device.name,
            &list(&[at]),
        ]);
        let connection = session.connection.clone();
        let result = run_session(&shared, session).await;
        // Zero says that the user is done. Otherwise the host can expect us back.
        connection.close(u32::from(!shared.stopping()).into(), b"");
        if shared.stopping() {
            return;
        }
        if let Err(reason) = result {
            // The host may be restarting its graphics driver, so a stream that worked gets
            // another chance.
            if !connected_before {
                return shared.fail(&reason);
            }
            sleep(RETRY_INTERVAL).await;
        }
        connected_before = true;
        shared.news.tell(&["lost-connection"]);
    }
}

fn words(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Runs until the connection ends or falls silent.
async fn run_session(shared: &Arc<Shared>, mut session: Session) -> Result<(), String> {
    let wishes = &shared.wishes;
    let start = Control::Start(Start {
        codec: wishes.codec,
        max_fps: wishes.max_fps,
        max_mbps: wishes.max_mbps,
        audio: shared.sound.is_some(),
        second_monitor: wishes.second_monitor,
        match_display: wishes.match_display,
    });
    control::send(&mut session.control.0, &start)
        .await
        .map_err(words)?;
    let mut limit = START_LIMIT;
    let port = loop {
        let message = tokio::select! {
            message = timeout(limit, control::receive(&mut session.control.1)) => message,
            () = shared.stop.notified() => return Ok(()),
        };
        let message = message.map_err(|_| words(Error::Unreachable))?;
        match message.map_err(words)? {
            Control::Started { port } => break port,
            Control::Failed(reason) => return Err(reason),
            Control::Notice(text) => {
                shared.note(&text);
            }
            Control::Preparing => limit = PREPARE_LIMIT,
            _ => return Err(words(Error::Protocol)),
        }
    };
    if session.more && wishes.hdr {
        let look = Control::Look {
            hdr: true,
            sharp: false,
        };
        control::send(&mut session.control.0, &look)
            .await
            .map_err(words)?;
    }
    let (sender, receiver) = net::media::open(&session, Role::Viewer, Some(port)).map_err(words)?;
    if let Some(sound) = &shared.sound {
        lock(sound).new_connection();
    }
    shared.text.store(session.text, Relaxed);
    let link = Arc::new(Link::new(sender));
    // The host counts from the start again, and knows no pads.
    lock(&shared.shapes).clear();
    *lock(&shared.pads) = Default::default();
    shared.has_playstation.store(false, Relaxed);
    *lock(&shared.link) = Some(link.clone());

    if let Some(folder) = &wishes.clipboard {
        let (news, folder) = (shared.news.clone(), folder.clone());
        let show = move |content| give(&news, &folder, content);
        *lock(&shared.clipboard) = Some(clipboard::start_plain(&session.connection, show));
        // Kotlin answers with what was copied here.
        shared.news.tell(&["clip"]);
    }

    let receive = task::spawn_blocking({
        let (shared, link) = (shared.clone(), link.clone());
        move || link.receive(&*shared, receiver, None)
    });
    let report = task::spawn_blocking({
        let link = link.clone();
        move || link.keep_host_informed()
    });

    // Reading a message must not be cut short, so it gets its own task.
    let (forward, mut messages) = mpsc::channel(4);
    let mut from_host = session.control.1;
    let reader = tokio::spawn(async move {
        while let Ok(message) = control::receive(&mut from_host).await {
            if forward.send(message).await.is_err() {
                break;
            }
        }
    });
    let to_host = &mut session.control.0;
    let result = follow(shared, &link, &session.connection, to_host, &mut messages).await;
    if shared.stopping() {
        // Nothing may stay held. It is repeated until the host confirms, so give it a moment.
        link.input(InputEvent::ReleaseAll);
        sleep(Duration::from_millis(30)).await;
    }
    link.stop();
    reader.abort();
    *lock(&shared.link) = None;
    *lock(&shared.clipboard) = None;
    *lock(&shared.cursor) = CursorState::default();
    let _ = receive.await;
    let _ = report.await;
    result
}

/// Gives Kotlin what was copied on the PC. Pictures go through a file, since they may be larger than
/// what Java can hold. There is only ever one, so that they never fill the disk.
fn give(news: &News, folder: &Path, content: Content) {
    let (end, bytes) = match content {
        Content::Text(text) => return news.tell(&["clip-text", &text]),
        Content::LongText => return news.tell(&["clip-long"]),
        Content::Png(bytes) => ("png", bytes),
        Content::Bmp(bytes) => ("bmp", bytes),
    };
    let path = folder.join(format!("new.{end}"));
    let half = folder.join("half");
    // Whoever still reads the last one keeps it.
    if std::fs::write(&half, bytes).is_ok() && std::fs::rename(&half, &path).is_ok() {
        news.tell(&["clip-picture", &path.to_string_lossy()]);
    }
}

async fn follow(
    shared: &Shared,
    link: &link::Link,
    connection: &net::Connection,
    to_host: &mut net::SendStream,
    messages: &mut mpsc::Receiver<Control>,
) -> Result<(), String> {
    let mut display = shared.wanted_display.subscribe();
    let mut one_window = shared.one_window.subscribe();
    // A new connection begins with the first display, and with all of it. This order, because
    // another display ends the view of a window.
    let shown = *display.borrow_and_update();
    if shown != 0 {
        let show = Control::Show(shown);
        control::send(to_host, &show).await.map_err(words)?;
    }
    if *one_window.borrow_and_update() {
        let only = Control::OneWindow(true);
        control::send(to_host, &only).await.map_err(words)?;
    }
    let mut check = interval(Duration::from_millis(100));
    // What the host said last, and when. It tells why it ends a session right before it does.
    let mut said: Option<(String, Instant)> = None;
    loop {
        tokio::select! {
            _ = connection.closed() => {
                // The host's last words may still be waiting.
                while let Ok(message) = messages.try_recv() {
                    if let Control::Failed(reason) = message {
                        return Err(reason);
                    }
                }
                return Ok(());
            }
            () = shared.stop.notified() => return Ok(()),
            Ok(()) = display.changed() => {
                let show = Control::Show(*display.borrow_and_update());
                control::send(to_host, &show).await.map_err(words)?;
            }
            Ok(()) = one_window.changed() => {
                let only = Control::OneWindow(*one_window.borrow_and_update());
                control::send(to_host, &only).await.map_err(words)?;
            }
            message = messages.recv() => match message {
                Some(Control::Failed(reason)) => return Err(reason),
                Some(Control::Removed) => {
                    let why = said.filter(|(_, at)| at.elapsed() < Duration::from_secs(1));
                    let why = why.map(|(text, _)| text);
                    shared.fail(why.as_deref().unwrap_or("The other device went back to its own screen."));
                    return Ok(());
                }
                Some(Control::Notice(text)) => {
                    said = Some((shared.note(&text), Instant::now()));
                }
                Some(Control::Displays { shown, sizes }) => {
                    let [shown, count] = [shown.into(), sizes.len()].map(|n: usize| n.to_string());
                    shared.news.tell(&["displays", &shown, &count]);
                }
                Some(Control::Abilities { touch, microphone, windows, playstation }) => {
                    shared.is_heard.store(microphone, Relaxed);
                    shared.has_playstation.store(playstation, Relaxed);
                    let all = [touch, microphone, windows, playstation];
                    let all = all.map(|on| if on { "1" } else { "0" });
                    shared.news.tell(&["abilities", all[0], all[1], all[2], all[3]]);
                }
                Some(Control::OneWindow(on)) => {
                    shared.has_one_window(on);
                    shared.news.tell(&["one-window", if on { "1" } else { "0" }]);
                }
                Some(Control::CursorShape(shape)) => {
                    let mut shapes = lock(&shared.shapes);
                    shapes.insert(shape.id, shape);
                    if shapes.len() > MAX_SHAPES {
                        shapes.pop_first();
                    }
                }
                Some(Control::Rumble { pad, large, small }) => {
                    let [pad, large, small] = [pad, large, small].map(|n| n.to_string());
                    shared.news.tell(&["rumble", &pad, &large, &small]);
                }
                Some(Control::NoGamepad { installed }) => {
                    shared.news.tell(&["no-gamepad", if installed { "refused" } else { "missing" }]);
                }
                Some(_) => {}
                None => {
                    // The stream ended, so the connection is about to.
                    connection.closed().await;
                    return Ok(());
                }
            },
            _ = check.tick() => {
                if shared.stopping() || link.silence() > SILENCE_LIMIT {
                    return Ok(());
                }
            }
        }
    }
}
