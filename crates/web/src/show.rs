//! One browser that looks at this PC.
//!
//! ```text
//! link threads:    this PC's Tether -> frames and sound -> RTP -> browser
//! receive thread:  browser -> input and reports -> the link, which repeats them until confirmed
//! clock thread:    what WebRTC has to do when nothing arrives
//! a task:          messages on the control stream, both ways
//! ```
//!
//! The browser's messages are those of any viewer, in the same bytes: input packets, reports and
//! statuses on a channel that may lose them, and everything else on one that may not.

use crate::door::Visitor;
use crate::{Error, Options, Result};
use net::media::Role;
use net::{DeviceId, Node, Session, control};
use proto::packet::{Kind, MAX_DATAGRAM};
use proto::wire::{
    AudioPacket, Control, CursorState, InputEvent, InputPacket, Report, Start, Status, VideoCodec,
};
use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};
use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Frequency, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive, Transmit};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};
use stream::assembler::Frame;
use stream::clock::{self, Ns};
use stream::link::Totals;
use stream::order::Inbox;
use stream::{Link, SLICE_FRAMES, Sink};
use tokio::sync::{Notify, mpsc};
use tokio::time::{sleep, timeout};

const START_LIMIT: Duration = Duration::from_secs(5);
/// From the answer until the browser is connected.
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// The browser reports 20 times a second. A page in the background does not, and needs no picture.
const PAUSE_AFTER: Duration = Duration::from_millis(1500);
/// Nothing stays held for a browser that has fallen silent.
const RELEASE_AFTER: Duration = Duration::from_millis(700);
/// After this long in the background it has to start again.
const FORGET_AFTER: Duration = Duration::from_secs(600);
const TICK: Duration = Duration::from_millis(4);
const RECEIVE_LIMIT: Duration = Duration::from_millis(100);
/// This PC's Tether is on the same machine, so silence means that it is gone.
const SILENCE_LIMIT: Duration = Duration::from_millis(2500);
/// Packets that may leave back to back, and how fast the others follow. As in [`stream::send`].
const BURST: usize = 8;
const GAP: Duration = Duration::from_nanos(MAX_DATAGRAM as u64 * 8 * BURST as u64 * 5 / 4);
/// More than this in one message is more than a browser takes. Only huge pointers are larger.
const MAX_MESSAGE: usize = 200 << 10;
/// What waits for a browser that does not read.
const MAX_WAITING: usize = 200;
/// H.264 has no level for more at the usual sizes of screens.
const MAX_FPS: u16 = 120;
/// Codecs in our words, and the label of each channel in the page's.
const LOSSY: &str = "now";
const SURE: &str = "sure";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The browsers that look at this PC now.
#[derive(Clone, Default)]
pub struct Shows(Arc<Mutex<HashMap<DeviceId, Weak<Show>>>>);

/// What the page wants: a word for the codec, its refresh rate, and then the offer.
struct Wish<'a> {
    codec: VideoCodec,
    fps: u16,
    offer: &'a str,
}

impl<'a> Wish<'a> {
    fn parse(body: &'a str) -> Option<Self> {
        let (first, offer) = body.split_once('\n')?;
        let (codec, fps) = first.split_once(' ')?;
        Some(Self {
            codec: match codec {
                "h264" => VideoCodec::H264,
                "h265" => VideoCodec::Hevc,
                _ => return None,
            },
            fps: fps.parse::<u16>().ok()?.clamp(1, MAX_FPS),
            offer,
        })
    }
}

impl Shows {
    pub fn end(&self) {
        for show in lock(&self.0).values().filter_map(Weak::upgrade) {
            show.end("Viewing in a browser was turned off on the PC.");
        }
    }

    /// Connects the browser to this PC, and returns the answer to its offer.
    pub async fn start(
        &self,
        visitor: Visitor,
        body: &str,
        here: SocketAddr,
        options: &Options,
    ) -> Result<String> {
        // The PC decides first. Nobody else gets to see more of our code.
        let (node, mut session) = visitor.enter(options).await?;
        let odd = || Error::Offer("it makes no sense".into());
        let wish = Wish::parse(body).ok_or_else(odd)?;
        let offer = SdpOffer::from_sdp_string(wish.offer).map_err(|_| odd())?;
        let socket = UdpSocket::bind((here.ip(), 0))?;
        net::media::make_room(&socket);
        socket.set_read_timeout(Some(RECEIVE_LIMIT))?;
        let (engine, answer) = Engine::new(offer, wish.codec, socket.local_addr()?)?;

        let start = Start {
            codec: wish.codec,
            max_fps: wish.fps,
            max_mbps: 0,
            audio: true,
            second_monitor: None,
            match_display: None,
        };
        let port = begin(&mut session, start).await?;
        let (sender, receiver) = net::media::open(&session, Role::Viewer, Some(port))?;
        let link = Arc::new(Link::new(sender));
        let (to_pc, messages) = mpsc::channel(16);
        let show = Arc::new(Show {
            at: socket.local_addr()?,
            socket,
            engine: Mutex::new(engine),
            link: link.clone(),
            to_pc,
            inbox: Mutex::default(),
            cursor: Mutex::default(),
            echo: AtomicU64::new(0),
            last_frame: AtomicU32::new(0),
            heard: AtomicU64::new(0),
            started: Instant::now(),
            holds: AtomicBool::new(false),
            over: OnceLock::new(),
            ended: Notify::new(),
        });
        {
            let mut all = lock(&self.0);
            all.retain(|_, show| show.strong_count() > 0);
            // The same browser is back, perhaps in another window.
            if let Some(old) = all.insert(node.id(), Arc::downgrade(&show))
                && let Some(old) = old.upgrade()
            {
                old.end("Tether was opened in another window of this browser.");
            }
        }
        // Blocking work, which the runtime would wait for if it were its own.
        let begin_thread = options.begin_thread;
        spawn("web picture", begin_thread, {
            let (show, link) = (show.clone(), link.clone());
            move || {
                let _ = link.receive(&*show, receiver, None);
                show.end("");
            }
        })?;
        spawn("web reports", begin_thread, move || {
            link.keep_host_informed()
        })?;
        spawn("web receive", begin_thread, {
            let show = show.clone();
            move || show.receive()
        })?;
        spawn("web clock", begin_thread, {
            let show = show.clone();
            move || show.keep_time()
        })?;
        tokio::spawn(follow(show, node, session, messages));
        Ok(answer)
    }
}

fn spawn(name: &str, begin: fn(), work: impl FnOnce() + Send + 'static) -> Result<()> {
    thread::Builder::new().name(name.into()).spawn(move || {
        begin();
        work();
    })?;
    Ok(())
}

/// Asks this PC for its picture, and returns where it comes from.
async fn begin(session: &mut Session, start: Start) -> Result<u16> {
    control::send(&mut session.control.0, &Control::Start(start)).await?;
    loop {
        let message = timeout(START_LIMIT, control::receive(&mut session.control.1)).await;
        match message.map_err(|_| net::Error::Unreachable)?? {
            Control::Started { port } => return Ok(port),
            Control::Failed(reason) => return Err(Error::Refused(reason)),
            Control::Notice(_) | Control::Preparing => {}
            _ => return Err(net::Error::Protocol.into()),
        }
    }
}

/// WebRTC, and what the browser's offer turned into.
struct Engine {
    rtc: Rtc,
    video: Option<(Mid, Pt)>,
    sound: Option<(Mid, Pt)>,
    lossy: Option<ChannelId>,
    sure: Option<ChannelId>,
    /// For `sure`, which opens last.
    waiting: VecDeque<Vec<u8>>,
    /// When it wants to be called without a reason.
    due: Instant,
    connected: bool,
}

/// What the browser said.
enum Heard {
    Lossy(Vec<u8>),
    Sure(Vec<u8>),
    /// It cannot show what comes, until the next keyframe.
    Broken,
    Gone,
}

fn refused(error: impl std::fmt::Display) -> Error {
    Error::Offer(error.to_string())
}

impl Engine {
    fn new(offer: SdpOffer, codec: VideoCodec, at: SocketAddr) -> Result<(Self, String)> {
        let mut config = RtcConfig::new().clear_codecs().enable_opus(true, false);
        config = match codec {
            VideoCodec::H264 => config.enable_h264(true),
            _ => config.enable_h265(true),
        };
        let now = Instant::now();
        // We are at a known address and the browser comes to us, so nobody has to help us meet.
        let mut rtc = config.set_ice_lite(true).build(now);
        rtc.add_local_candidate(Candidate::host(at, "udp").map_err(refused)?);
        let answer = rtc.sdp_api().accept_offer(offer).map_err(refused)?;
        let mut engine = Self {
            rtc,
            video: None,
            sound: None,
            lossy: None,
            sure: None,
            waiting: VecDeque::new(),
            due: now,
            connected: false,
        };
        engine.drain(&mut Vec::new(), &mut Vec::new())?;
        let answer = answer.to_sdp_string();
        let name = match codec {
            VideoCodec::H264 => "H264/90000",
            _ => "H265/90000",
        };
        if !answer.contains(name) {
            return Err(Error::Offer("this browser has no decoder for it".into()));
        }
        Ok((engine, answer))
    }

    /// Has to follow every change.
    fn drain(&mut self, out: &mut Vec<Transmit>, heard: &mut Vec<Heard>) -> Result<()> {
        loop {
            match self.rtc.poll_output().map_err(refused)? {
                Output::Timeout(due) => {
                    self.due = due;
                    return Ok(());
                }
                Output::Transmit(packet) => out.push(packet),
                Output::Event(event) => self.event(event, heard),
            }
        }
    }

    fn event(&mut self, event: Event, heard: &mut Vec<Heard>) {
        match event {
            Event::MediaAdded(media) => {
                let pt = self.best(media.mid);
                match media.kind {
                    MediaKind::Video => self.video = pt,
                    MediaKind::Audio => self.sound = pt,
                }
            }
            Event::Connected => {
                self.connected = true;
                // It has seen nothing so far.
                heard.push(Heard::Broken);
            }
            Event::ChannelOpen(id, label) => match label.as_str() {
                LOSSY => self.lossy = Some(id),
                SURE => {
                    self.sure = Some(id);
                    self.say_waiting();
                }
                _ => {}
            },
            Event::ChannelData(data) if Some(data.id) == self.lossy => {
                heard.push(Heard::Lossy(data.data));
            }
            Event::ChannelData(data) if Some(data.id) == self.sure => {
                heard.push(Heard::Sure(data.data));
            }
            Event::KeyframeRequest(_) => heard.push(Heard::Broken),
            Event::IceConnectionStateChange(IceConnectionState::Disconnected)
            | Event::Closed
            | Event::ChannelClose(_) => heard.push(Heard::Gone),
            _ => {}
        }
    }

    /// The number that the browser gave to the codec that suits us best.
    fn best(&mut self, mid: Mid) -> Option<(Mid, Pt)> {
        let writer = self.rtc.writer(mid)?;
        let worth = |params: &&str0m::format::PayloadParams| {
            let format = params.spec().format;
            // Large pictures do not fit without this mode. Then the profile, where high is best.
            (format.packetization_mode, format.profile_level_id)
        };
        let usable = writer.payload_params().filter(|params| {
            params.spec().codec != Codec::H264 || params.spec().format.packetization_mode == Some(1)
        });
        usable.max_by_key(worth).map(|params| (mid, params.pt()))
    }

    fn say(&mut self, bytes: Vec<u8>) {
        if bytes.len() <= MAX_MESSAGE && self.waiting.len() < MAX_WAITING {
            self.waiting.push_back(bytes);
            self.say_waiting();
        }
    }

    fn say_waiting(&mut self) {
        let Some(mut channel) = self.sure.and_then(|id| self.rtc.channel(id)) else {
            return;
        };
        while let Some(next) = self.waiting.front()
            && let Ok(true) = channel.write(true, next)
        {
            self.waiting.pop_front();
        }
    }
}

pub struct Show {
    at: SocketAddr,
    socket: UdpSocket,
    engine: Mutex<Engine>,
    link: Arc<Link>,
    to_pc: mpsc::Sender<Control>,
    inbox: Mutex<Inbox>,
    cursor: Mutex<CursorState>,
    /// The time in the browser's newest report.
    echo: AtomicU64,
    last_frame: AtomicU32,
    /// When the browser last reported. Zero before the first time.
    heard: AtomicU64,
    started: Instant,
    /// The browser may be holding something down.
    holds: AtomicBool,
    /// Why it is over, in words for the browser.
    over: OnceLock<String>,
    ended: Notify,
}

impl Show {
    fn end(&self, why: &str) {
        if self.over.set(why.into()).is_ok() {
            self.link.stop();
            self.ended.notify_one();
        }
    }

    fn is_over(&self) -> bool {
        self.over.get().is_some()
    }

    /// Everything that is done with WebRTC goes through here. Sends what comes of it, and handles what
    /// the browser said.
    fn with(&self, work: impl FnOnce(&mut Engine)) {
        let (mut out, mut heard) = (Vec::new(), Vec::new());
        let result = {
            let mut engine = lock(&self.engine);
            work(&mut engine);
            let result = engine.drain(&mut out, &mut heard);
            if !engine.rtc.is_alive() {
                heard.push(Heard::Gone);
            }
            result
        };
        self.send(&out);
        for one in heard {
            match one {
                Heard::Lossy(bytes) => self.lossy(&bytes),
                Heard::Sure(bytes) => self.sure(&bytes),
                Heard::Broken => self.link.rejected(self.last_frame.load(Relaxed).into()),
                Heard::Gone => self.end(""),
            }
        }
        if result.is_err() {
            self.end("The connection to this browser failed.");
        }
    }

    /// Spreads many packets out a little, or small buffers on the way overflow.
    fn send(&self, packets: &[Transmit]) {
        let start = Instant::now();
        for (burst, packets) in (0u32..).zip(packets.chunks(BURST)) {
            while start.elapsed() < GAP * burst {
                std::hint::spin_loop();
            }
            for packet in packets {
                // A network that is briefly gone looks like packet loss.
                let _ = self.socket.send_to(&packet.contents, packet.destination);
            }
        }
    }

    fn receive(&self) {
        let mut buffer = vec![0; 2048];
        while !self.is_over() {
            let (len, source) = match self.socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(error) => match error.kind() {
                    ErrorKind::WouldBlock | ErrorKind::TimedOut => continue,
                    // An unreachable browser, or an oversized packet. ICE notices if that lasts.
                    _ => {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                },
            };
            let Ok(contents) = buffer[..len].try_into() else {
                continue;
            };
            let packet = Receive {
                proto: Protocol::Udp,
                source,
                destination: self.at,
                contents,
            };
            let input = Input::Receive(Instant::now(), packet);
            self.with(|engine| {
                // Strangers can send to this port as well.
                if engine.rtc.accepts(&input) {
                    let _ = engine.rtc.handle_input(input);
                }
            });
        }
    }

    fn keep_time(&self) {
        while !self.is_over() {
            thread::sleep(TICK);
            let now = Instant::now();
            if lock(&self.engine).due <= now {
                self.with(|engine| {
                    let _ = engine.rtc.handle_input(Input::Timeout(now));
                    engine.say_waiting();
                });
            }
            let silent = match self.heard.load(Relaxed) {
                0 if self.started.elapsed() > CONNECT_LIMIT => {
                    self.end("The browser did not connect.");
                    continue;
                }
                0 => continue,
                heard => Duration::from_nanos(clock::now().saturating_sub(heard)),
            };
            if silent > RELEASE_AFTER && self.holds.swap(false, Relaxed) {
                self.link.input(InputEvent::ReleaseAll);
            }
            if silent > FORGET_AFTER {
                self.end("");
            }
            self.link.pause(silent > PAUSE_AFTER);
            if self.link.silence() > SILENCE_LIMIT {
                self.end("Tether on the PC stopped answering.");
            }
        }
    }

    /// A message that may get lost. What is malformed is ignored.
    fn lossy(&self, bytes: &[u8]) {
        let Some((&kind, payload)) = bytes.split_first() else {
            return;
        };
        if kind == Kind::Input as u8 {
            let Ok(packet) = InputPacket::parse(payload) else {
                return;
            };
            // While holding the lock, so that events leave in order.
            let mut inbox = lock(&self.inbox);
            let new = inbox.accept(&packet);
            if !new.is_empty() {
                self.holds.store(true, Relaxed);
                self.link.inputs(new);
            }
        } else if kind == Kind::Report as u8 {
            let Ok(report) = Report::parse(payload) else {
                return;
            };
            self.heard.store(clock::now(), Relaxed);
            self.echo.fetch_max(report.time, Relaxed);
            let totals = Totals {
                received: report.packets_received,
                expected: report.packets_expected,
                bytes: 0,
            };
            let queueing = Duration::from_micros(report.queue_us.into());
            self.link.beyond(totals, queueing);
        } else {
            return;
        }
        self.send_status();
    }

    fn send_status(&self) {
        let mut bytes = vec![Kind::Status as u8];
        Status {
            echo: self.echo.load(Relaxed),
            echo_age: 0,
            time: clock::now(),
            last_frame: self.last_frame.load(Relaxed),
            next_input: lock(&self.inbox).next,
            cursor: *lock(&self.cursor),
        }
        .write(&mut bytes);
        self.with(|engine| {
            if let Some(mut channel) = engine.lossy.and_then(|id| engine.rtc.channel(id)) {
                let _ = channel.write(true, &bytes);
            }
        });
    }

    /// A message for the PC. The browser may say only what its page can.
    fn sure(&self, bytes: &[u8]) {
        if let Ok(message @ (Control::Show(_) | Control::SecureAttention | Control::OneWindow(_))) =
            Control::parse(bytes)
        {
            let _ = self.to_pc.try_send(message);
        }
    }
}

impl Sink for Show {
    fn frame(&self, frame: Frame, received: Ns) {
        self.last_frame.store(frame.id, Relaxed);
        let captured = match self.link.local(frame.header.captured) {
            0 => received,
            captured => captured,
        };
        let time = MediaTime::from_90khz((u128::from(captured) * 9 / 100_000) as u64);
        self.with(|engine| {
            let Some((mid, pt)) = engine.video.filter(|_| engine.connected) else {
                return;
            };
            if let Some(writer) = engine.rtc.writer(mid) {
                // Show it at once, instead of collecting a few.
                let writer = writer.playout_delay(MediaTime::ZERO, MediaTime::ZERO);
                let _ = writer.write(pt, Instant::now(), time, frame.data);
            }
        });
    }

    /// None ever waits here.
    fn waiting(&self) -> usize {
        0
    }

    fn sound(&self, packet: &AudioPacket) {
        let time = u64::from(packet.number) * SLICE_FRAMES as u64;
        let time = MediaTime::new(time, Frequency::FORTY_EIGHT_KHZ);
        self.with(|engine| {
            if let Some((mid, pt)) = engine.sound.filter(|_| engine.connected)
                && let Some(writer) = engine.rtc.writer(mid)
            {
                let _ = writer.write(pt, Instant::now(), time, packet.current);
            }
        });
    }

    fn cursor(&self, cursor: CursorState) {
        let old = std::mem::replace(&mut *lock(&self.cursor), cursor);
        // The browser moves its own pointer, so only its looks matter.
        if (old.visible, old.shape) != (cursor.visible, cursor.shape) {
            self.send_status();
        }
    }
}

/// Passes messages on, until either side is gone.
async fn follow(show: Arc<Show>, node: Node, session: Session, mut to_pc: mpsc::Receiver<Control>) {
    let (mut send, mut receive) = session.control;
    // Reading a message must not be cut short, so it gets its own task.
    let reader = tokio::spawn({
        let show = show.clone();
        async move {
            while let Ok(message) = control::receive(&mut receive).await {
                match &message {
                    Control::Failed(why) => return show.end(why),
                    Control::CursorShape(_)
                    | Control::Notice(_)
                    | Control::Displays { .. }
                    | Control::Abilities { .. }
                    | Control::OneWindow(_) => show.with(|engine| engine.say(message.encode())),
                    _ => {}
                }
            }
            show.end("The PC ended the connection.");
        }
    });
    loop {
        tokio::select! {
            () = show.ended.notified() => break,
            Some(message) = to_pc.recv() => {
                if control::send(&mut send, &message).await.is_err() {
                    show.end("The PC ended the connection.");
                }
            }
        }
    }
    reader.abort();
    // Nothing may stay held on the PC. It lets go by itself as soon as the connection closes.
    session.connection.close(0u32.into(), b"");
    node.shut_down().await;
    let why = show.over.get().cloned().unwrap_or_default();
    show.with(|engine| engine.say(Control::Failed(why).encode()));
    // Time for these words to arrive.
    for _ in 0..10 {
        sleep(Duration::from_millis(30)).await;
        show.with(|engine| {
            let _ = engine.rtc.handle_input(Input::Timeout(Instant::now()));
        });
    }
    show.with(|engine| {
        let _ = engine.rtc.close();
    });
}
