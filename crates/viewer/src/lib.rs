//! Shows a paired host's screen.
//!
//! ```text
//! window thread:   messages and input -> host (the caller's thread)
//! receive thread:  UDP -> frames in order -> Handoff
//! report thread:   loss, delay and input -> host
//! sound thread:    buffered sound -> output device
//! gamepad thread:  gamepads -> host
//! render thread:   Handoff -> decode -> present
//! panel thread:    measurements -> picture that is drawn over the video
//! ```

mod controls;
mod error;
mod meter;
mod pads;
mod paint;
pub mod panel;
mod render;
mod speech;
pub mod stats;
mod window;

pub use error::{Result, ViewerError};
pub use pads::NOTE;
pub use stream::Simulation;

use audio::Sound;
use audio::playback::Problem;
use input::cursor::Cursor;
use media::clock::{self, Ns};
use media::handoff::Handoff;
use media::present::PresentMode;
use media::{Display, EncodedFrame, FrameTimes, Gpu, Size};
use net::media::Role;
use net::{DeviceId, Node, Session, control};
use panel::Panel;
use proto::wire::AudioPacket;
use proto::wire::{Control, CursorShape, CursorState, Start, VideoCodec};
use stats::{Stats, Summary};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use stream::assembler::Frame;
use stream::{Link, Sink, link};
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::{interval, sleep, timeout};
use window::Window;

const START_LIMIT: Duration = Duration::from_secs(5);
/// Long enough for a person to come to the host and answer.
const PREPARE_LIMIT: Duration = Duration::from_secs(180);
/// The host answers 40 times a second, so this long without a word means it is gone.
const SILENCE_LIMIT: Duration = Duration::from_millis(2500);
const RETRY_INTERVAL: Duration = Duration::from_millis(500);
/// Twice as many as the host remembers.
const MAX_SHAPES: usize = 128;
const REPORT_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub struct Options {
    /// The display to show the stream on.
    pub display: u32,
    pub fullscreen: bool,
    pub present: PresentMode,
    pub codec: VideoCodec,
    pub max_mbps: Option<u16>,
    /// For testing with both ends on one machine: the stream must not show itself.
    pub hide_from_capture: bool,
    pub audio: bool,
    /// Do everything for sound except being heard. For testing on a single machine, where the
    /// host would record its own echo.
    pub mute: bool,
    /// Do not send keyboard and mouse input.
    pub view_only: bool,
    /// Send this machine's gamepads.
    pub gamepads: bool,
    /// Show the panel with the measurements from the start.
    pub measurements: bool,
    /// Send the left mouse button as the right one, and the other way round.
    pub swap_buttons: bool,
    pub reverse_scroll: bool,
    /// Send the Windows key, Alt+Tab and the like to the host. Otherwise this machine acts on
    /// them.
    pub windows_keys: bool,
    /// Never more frames per second than this. The display's refresh rate limits them too.
    pub max_fps: Option<u16>,
    /// Share the clipboard. With `view_only`, only what the host copies.
    pub clipboard: bool,
    /// Extend the host's desktop onto this display, instead of showing what the host shows.
    pub second_monitor: bool,
    /// Let the host's display have this one's size and refresh rate meanwhile. Has no effect
    /// together with `second_monitor`.
    pub match_display: bool,
    /// Let the host's programs hear this machine's microphone, if it has a virtual one.
    pub microphone: bool,
    /// Ask for HDR, if this display shows it.
    pub hdr: bool,
    /// Ask for colours in the full resolution, which makes coloured text sharper. The host's
    /// graphics card then has twice as many pixels to compress.
    pub sharp: bool,
    /// Take the time once the GPU has finished each frame. For measuring only.
    pub wait_gpu: bool,
    /// Stop this long after the first frame.
    pub length: Option<Duration>,
    pub csv: Option<PathBuf>,
    pub simulation: Option<Simulation>,
    /// Notify them to pause the viewer from outside, and to go on.
    pub pause: Arc<Notify>,
    pub resume: Arc<Notify>,
    /// Notify it to end the viewer from outside.
    pub quit: Arc<Notify>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            display: 0,
            fullscreen: true,
            present: PresentMode::Immediate,
            codec: VideoCodec::Hevc,
            max_mbps: None,
            hide_from_capture: false,
            audio: true,
            mute: false,
            view_only: false,
            gamepads: true,
            measurements: false,
            swap_buttons: false,
            reverse_scroll: false,
            windows_keys: true,
            max_fps: None,
            clipboard: true,
            second_monitor: false,
            match_display: false,
            microphone: false,
            hdr: false,
            sharp: false,
            wait_gpu: false,
            length: None,
            csv: None,
            simulation: None,
            pause: Arc::default(),
            resume: Arc::default(),
            quit: Arc::default(),
        }
    }
}

/// What `say` receives when the user pauses and goes on.
pub const PAUSED: &str = "Paused";
pub const RESUMED: &str = "Resumed";

/// How a run went, over all connections.
pub struct Report {
    pub summary: Summary,
    pub seconds: f64,
    pub connections: u32,
    pub packets_lost_percent: f64,
    /// Losses that error correction could not repair.
    pub breaks: u64,
}

/// A compressed frame, and when its last packet arrived.
struct Arrived {
    frame: EncodedFrame,
    received: Ns,
}

struct Viewer {
    options: Options,
    window: isize,
    refresh_hz: u16,
    /// Of this machine's display, in pixels.
    display_size: (u16, u16),
    frames: Handoff<Arrived>,
    stats: Mutex<Stats>,
    panel: Arc<Panel>,
    /// `None` if the user wants no sound.
    sound: Option<Mutex<Sound>>,
    /// The size of the host's screen.
    picture: Mutex<Size>,
    /// `None` until the host has told.
    host_cursor: Mutex<Option<CursorState>>,
    /// The host's pointer images by [`CursorShape::id`].
    shapes: Mutex<BTreeMap<u32, Cursor>>,
    link: Mutex<Option<Arc<Link>>>,
    pads: pads::Pads,
    /// Totals of the links that have ended.
    ended: Mutex<Ended>,
    error: Mutex<Option<ViewerError>>,
    /// The window is out of the way, and nothing is sent either way.
    paused: AtomicBool,
    /// The host takes fingers and pens.
    takes_touch: AtomicBool,
    stopping: AtomicBool,
    stop: Notify,
    /// The user wants Ctrl+Alt+Del to be pressed on the host.
    attention: Notify,
    /// The user wants to see the host's next display.
    next_display: Notify,
    /// The host can show a single window, and does now.
    has_windows: AtomicBool,
    one_window: AtomicBool,
    /// The user wants to see one window, or the whole screen again.
    change_window: Notify,
    say: Box<dyn Fn(&str) + Send + Sync>,
}

#[derive(Default)]
struct Ended {
    received: u64,
    expected: u64,
    breaks: u64,
    connections: u32,
}

impl Viewer {
    fn link(&self) -> Option<Arc<Link>> {
        lock(&self.link).clone()
    }

    fn host_cursor_is(&self, cursor: Option<CursorState>) {
        let look = |c: Option<CursorState>| c.map(|c| (c.visible, c.shape));
        let moves = self.options.second_monitor;
        let previous = std::mem::replace(&mut *lock(&self.host_cursor), cursor);
        if look(previous) != look(cursor) || moves && previous != cursor {
            window::cursor_changed(self.window);
        }
    }

    fn add_shape(&self, shape: &CursorShape) {
        // Without it, the usual arrow is shown.
        let Some(cursor) = Cursor::new(shape) else {
            return;
        };
        let mut shapes = lock(&self.shapes);
        shapes.insert(shape.id, cursor);
        if shapes.len() > MAX_SHAPES {
            shapes.pop_first();
        }
        drop(shapes);
        window::cursor_changed(self.window);
    }

    fn paused(&self) -> bool {
        self.paused.load(Relaxed)
    }

    /// Returns whether that is a change.
    fn pause(&self, paused: bool) -> bool {
        if self.paused.swap(paused, Relaxed) == paused {
            return false;
        }
        if let Some(link) = self.link() {
            link.pause(paused);
        }
        (self.say)(if paused { PAUSED } else { RESUMED });
        true
    }

    fn stop(&self) {
        self.stopping.store(true, Relaxed);
        self.stop.notify_waiters();
        self.frames.close();
    }

    fn next_display(&self) {
        if self.panel.choice().is_some() {
            self.next_display.notify_one();
        }
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Relaxed)
    }

    /// Passes on what the host says, also over the picture.
    fn notice(&self, text: &str) {
        let line = note(text);
        self.panel.note(line.strip_prefix(NOTE));
        (self.say)(&line);
    }

    /// Ends the whole run.
    fn fail(&self, error: ViewerError) {
        lock(&self.error).get_or_insert(error);
        window::finish(self.window);
    }
}

impl Sink for Viewer {
    fn frame(&self, frame: Frame, received: Ns) {
        let header = frame.header;
        let size = Size {
            width: header.width.into(),
            height: header.height.into(),
        };
        *lock(&self.picture) = size;
        let link = self.link();
        let local = |host: Ns| link.as_ref().map_or(0, |link| link.local(host));
        let times = FrameTimes {
            composed: local(header.composed),
            captured: local(header.captured),
            encoded: local(header.encoded),
            ..Default::default()
        };
        let arrived = Arrived {
            received,
            frame: EncodedFrame {
                data: frame.data,
                keyframe: header.keyframe,
                size,
                id: frame.id.into(),
                times,
            },
        };
        if header.keyframe {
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
        self.host_cursor_is(Some(cursor));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens a window on this thread and shows the host in it until the window is closed.
///
/// A connection that breaks is restored for as long as the window is open. Failing to connect
/// in the first place is an error. `say` receives a line of progress now and then. Each attempt
/// uses the newest `addresses`, because the host may have got another one meanwhile.
pub fn run(
    runtime: &Handle,
    node: Node,
    host: DeviceId,
    addresses: watch::Receiver<Vec<SocketAddr>>,
    options: Options,
    say: impl Fn(&str) + Send + Sync + 'static,
) -> Result<Report> {
    let gpu = Gpu::for_display(options.display)?;
    let window = Window::new(&gpu, options.fullscreen, options.hide_from_capture)?;
    let display = gpu.display()?;
    let rect = display.rect().unwrap_or_default();
    let side = |length: i32| length.clamp(0, u16::MAX.into()) as u16;
    let viewer = Arc::new(Viewer {
        window: window.raw(),
        display_size: (side(rect.right - rect.left), side(rect.bottom - rect.top)),
        refresh_hz: display.refresh_hz().min(u32::from(u16::MAX)) as u16,
        frames: Handoff::new(usize::MAX),
        stats: Mutex::new(Stats::new(options.csv.is_some())),
        panel: Arc::default(),
        sound: if options.audio {
            Some(Mutex::new(audio::sound()?))
        } else {
            None
        },
        picture: Mutex::default(),
        host_cursor: Mutex::default(),
        shapes: Mutex::default(),
        link: Mutex::default(),
        pads: Default::default(),
        ended: Mutex::default(),
        error: Mutex::default(),
        paused: AtomicBool::new(false),
        takes_touch: AtomicBool::new(false),
        has_windows: AtomicBool::new(false),
        one_window: AtomicBool::new(false),
        change_window: Notify::new(),
        stopping: AtomicBool::new(false),
        stop: Notify::new(),
        attention: Notify::new(),
        next_display: Notify::new(),
        say: Box::new(say),
        options,
    });
    let render = std::thread::Builder::new().name("render".into()).spawn({
        let viewer = viewer.clone();
        move || {
            let result = media::process::raise_priority()
                .map_err(ViewerError::from)
                .and_then(|()| render::run(&viewer));
            if let Err(error) = result {
                viewer.fail(error);
            }
        }
    })?;
    let play = std::thread::Builder::new().name("sound".into()).spawn({
        let viewer = viewer.clone();
        move || {
            if let Some(sound) = &viewer.sound {
                audio::playback::run(
                    || viewer.stopping(),
                    |out| {
                        lock(sound).pull(out);
                        if viewer.options.mute || viewer.paused() {
                            out.fill([0.0; 2]);
                        }
                    },
                    |problem| {
                        let text = match problem {
                            Problem::Mute => "This device is muted, so the other one's sound \
                                              cannot be heard."
                                .into(),
                            Problem::Failed(error) => {
                                format!("This device cannot play sound: {error}")
                            }
                        };
                        (viewer.say)(&note(&text));
                    },
                );
            }
        }
    })?;
    let pads = std::thread::Builder::new().name("gamepads".into()).spawn({
        let viewer = viewer.clone();
        move || {
            if viewer.options.gamepads && !viewer.options.view_only {
                pads::run(&viewer);
            }
        }
    })?;
    let quit = runtime.spawn({
        let viewer = viewer.clone();
        async move {
            let options = &viewer.options;
            loop {
                tokio::select! {
                    () = options.pause.notified() => window::pause(viewer.window, true),
                    () = options.resume.notified() => window::pause(viewer.window, false),
                    () = options.quit.notified() => break,
                }
            }
            window::finish(viewer.window);
        }
    });
    let sessions = runtime.spawn(sessions(viewer.clone(), node.clone(), host, addresses));

    let controls = controls::attach(viewer.clone(), &window);
    media::process::stay_awake(true);
    let _wifi = media::process::QuietWifi::start();
    window.run();
    quit.abort();
    drop(controls);
    viewer.stop();
    // The swapchain must be gone before the window is.
    let _ = render.join();
    let _ = play.join();
    let _ = pads.join();
    runtime.block_on(async {
        let _ = timeout(START_LIMIT, sessions).await;
        let _ = timeout(Duration::from_secs(1), node.shut_down()).await;
    });
    drop(window);

    if let Some(error) = lock(&viewer.error).take() {
        return Err(error);
    }
    let stats = lock(&viewer.stats);
    if let Some(path) = &viewer.options.csv {
        stats::write_csv(&stats, path)?;
    }
    let ended = lock(&viewer.ended);
    let first = stats.first_presented;
    Ok(Report {
        summary: stats.total.clone(),
        seconds: if first == 0 {
            0.0
        } else {
            (clock::now() - first) as f64 / 1e9
        },
        connections: ended.connections,
        packets_lost_percent: percent_lost(ended.received, ended.expected),
        breaks: ended.breaks,
    })
}

/// One line, whatever the host sends.
fn note(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("{NOTE}{text}")
}

fn percent_lost(received: u64, expected: u64) -> f64 {
    (1.0 - received as f64 / expected.max(1) as f64).max(0.0) * 100.0
}

/// A second monitor gets this as its refresh rate, and no display has less than 24.
fn frame_rate(refresh_hz: u16, limit: Option<u16>, second_monitor: bool) -> u16 {
    let lowest = if second_monitor { 24 } else { 1 };
    limit.map_or(refresh_hz, |limit| limit.max(lowest).min(refresh_hz))
}

/// Connects, and connects again whenever the connection is lost.
async fn sessions(
    viewer: Arc<Viewer>,
    node: Node,
    host: DeviceId,
    addresses: watch::Receiver<Vec<SocketAddr>>,
) {
    let mut connected_before = false;
    while !viewer.stopping() {
        let verb = if connected_before {
            "Reconnecting"
        } else {
            "Connecting"
        };
        window::set_title(viewer.window, &format!("Tether - {verb}"));
        let now = addresses.borrow().clone();
        let connected = tokio::select! {
            result = node.connect(&now, host) => result,
            () = viewer.stop.notified() => return,
        };
        let session = match connected {
            Ok(session) => session,
            Err(error @ net::Error::NotPaired) => return viewer.fail(error.into()),
            Err(error) if !connected_before => return viewer.fail(error.into()),
            Err(_) => {
                sleep(RETRY_INTERVAL).await;
                continue;
            }
        };
        let name = session.device.name.clone();
        window::set_title(viewer.window, &format!("Tether - {name}"));
        (viewer.say)(&format!(
            "Connected to {name} at {}",
            session.connection.remote_address()
        ));
        if connected_before {
            viewer.panel.note(None);
        }
        let connection = session.connection.clone();
        let result = run_session(&viewer, session).await;
        // Zero says that the user is done. Otherwise the host can expect us back.
        connection.close(u32::from(!viewer.stopping()).into(), b"");
        if let Err(error) = result
            && !viewer.stopping()
        {
            // The host may be restarting its graphics driver, so a stream that worked gets
            // another chance.
            if !connected_before {
                return viewer.fail(error);
            }
            (viewer.say)(&format!("{error}"));
            sleep(RETRY_INTERVAL).await;
        }
        connected_before = true;
        if !viewer.stopping() {
            // The last picture stays, and would look like a frozen screen.
            viewer.panel.note(Some("Connection lost, trying again"));
            (viewer.say)("Connection lost, trying again");
        }
    }
}

/// Runs until the connection ends or falls silent.
async fn run_session(viewer: &Arc<Viewer>, mut session: Session) -> Result<()> {
    let options = &viewer.options;
    let start = Control::Start(Start {
        codec: options.codec,
        max_fps: frame_rate(viewer.refresh_hz, options.max_fps, options.second_monitor),
        max_mbps: options.max_mbps.unwrap_or(0),
        audio: options.audio,
        second_monitor: options.second_monitor.then_some(viewer.display_size),
        match_display: (options.match_display && !options.second_monitor)
            .then_some(viewer.display_size),
    });
    control::send(&mut session.control.0, &start).await?;
    let mut limit = START_LIMIT;
    let port = loop {
        let message = tokio::select! {
            message = timeout(limit, control::receive(&mut session.control.1)) => message,
            () = viewer.stop.notified() => return Ok(()),
        };
        match message.map_err(|_| net::Error::Unreachable)?? {
            Control::Started { port } => break port,
            Control::Failed(reason) => return Err(ViewerError::Host(reason)),
            Control::Notice(text) => viewer.notice(&text),
            Control::Preparing if options.match_display && !options.second_monitor => {
                (viewer.say)("Changing the resolution of the other screen.");
                limit = PREPARE_LIMIT;
            }
            Control::Preparing => {
                (viewer.say)(
                    "Adding the second monitor. The first time, Windows asks for permission on \
                     the other machine.",
                );
                limit = PREPARE_LIMIT;
            }
            _ => return Err(net::Error::Protocol.into()),
        }
    };
    let look = Control::Look {
        hdr: options.hdr && Display::find(options.display).is_ok_and(|display| display.is_hdr()),
        sharp: options.sharp,
    };
    let usual = Control::Look {
        hdr: false,
        sharp: false,
    };
    if session.more && look != usual {
        control::send(&mut session.control.0, &look).await?;
    }
    let (sender, receiver) = net::media::open(&session, Role::Viewer, Some(port))?;
    if let Some(sound) = &viewer.sound {
        lock(sound).new_connection();
    }
    let link = Arc::new(Link::new(sender));
    *lock(&viewer.link) = Some(link.clone());
    if viewer.paused() {
        link.pause(true);
    }

    let receive = std::thread::Builder::new().name("receive".into()).spawn({
        let (viewer, link) = (viewer.clone(), link.clone());
        move || {
            // Without a raised priority it still works.
            let _ = media::process::raise_priority();
            let result = link.receive(&*viewer, receiver, viewer.options.simulation);
            if let Err(error) = result {
                viewer.fail(error.into());
            }
        }
    })?;
    let report = std::thread::Builder::new().name("report".into()).spawn({
        let link = link.clone();
        move || link.keep_host_informed()
    })?;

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

    let clipboard = options
        .clipboard
        .then(|| clipboard::start(&session.connection, Role::Viewer, options.view_only));

    let to_host = &mut session.control.0;
    let result = watch(viewer, &link, &session.connection, to_host, &mut messages).await;
    if let Some(clipboard) = clipboard {
        clipboard.stop().await;
    }
    link.stop();
    reader.abort();
    viewer.panel.set_choice(None);
    viewer.takes_touch.store(false, Relaxed);
    viewer.has_windows.store(false, Relaxed);
    viewer.one_window.store(false, Relaxed);
    *lock(&viewer.link) = None;
    viewer.host_cursor_is(None);
    // The host counts from the start again.
    lock(&viewer.shapes).clear();
    let _ = tokio::task::spawn_blocking(move || {
        let _ = receive.join();
        let _ = report.join();
    })
    .await;
    let totals = link.totals();
    let mut ended = lock(&viewer.ended);
    ended.received += totals.received;
    ended.expected += totals.expected;
    ended.breaks += link.breaks();
    ended.connections += 1;
    result
}

async fn watch(
    viewer: &Arc<Viewer>,
    link: &Arc<Link>,
    connection: &net::Connection,
    to_host: &mut net::SendStream,
    messages: &mut mpsc::Receiver<Control>,
) -> Result<()> {
    let mut check = interval(Duration::from_millis(100));
    let mut reported = (clock::now(), link.totals());
    loop {
        tokio::select! {
            _ = connection.closed() => {
                // The host's last words may still be waiting.
                while let Ok(message) = messages.try_recv() {
                    if let Control::Failed(reason) = message {
                        return Err(ViewerError::Host(reason));
                    }
                }
                return Ok(());
            }
            () = viewer.stop.notified() => return Ok(()),
            () = viewer.attention.notified() => {
                control::send(to_host, &Control::SecureAttention).await?;
            }
            () = viewer.next_display.notified() => {
                if let Some((shown, count)) = viewer.panel.choice() {
                    control::send(to_host, &Control::Show((shown + 1) % count.max(1))).await?;
                }
            }
            () = viewer.change_window.notified() => {
                let on = !viewer.one_window.load(Relaxed);
                control::send(to_host, &Control::OneWindow(on)).await?;
            }
            message = messages.recv() => match message {
                Some(Control::Failed(reason)) => return Err(ViewerError::Host(reason)),
                Some(Control::Removed) => {
                    (viewer.say)(if viewer.options.second_monitor {
                        "The second monitor was removed on the other machine."
                    } else {
                        "The other machine went back to its own screen."
                    });
                    window::finish(viewer.window);
                    while !viewer.stopping() {
                        sleep(Duration::from_millis(10)).await;
                    }
                    return Ok(());
                }
                Some(Control::Notice(text)) => viewer.notice(&text),
                Some(Control::CursorShape(shape)) => viewer.add_shape(&shape),
                Some(Control::Displays { shown, sizes }) => {
                    let count = sizes.len() as u8;
                    viewer.panel.set_choice((count > 1).then_some((shown, count)));
                }
                Some(Control::OneWindow(on)) => {
                    viewer.one_window.store(on, Relaxed);
                    if on {
                        viewer.notice("Only this window. Ctrl+Alt+Shift+O shows the whole screen again.");
                    }
                }
                Some(Control::Abilities {
                    touch,
                    microphone,
                    windows,
                    // XInput, where our pads come from, knows no such controller.
                    playstation: _,
                }) => {
                    viewer.has_windows.store(windows, Relaxed);
                    viewer.takes_touch.store(touch, Relaxed);
                    if viewer.options.microphone && !viewer.options.view_only {
                        if microphone {
                            speech::start(viewer.clone(), link.clone())?;
                        } else {
                            viewer.notice(speech::NOWHERE);
                        }
                    }
                }
                Some(Control::Rumble { pad, large, small }) => {
                    viewer.pads.rumble(pad, (large, small));
                }
                Some(Control::NoGamepad { installed }) => {
                    if let Some(note) = viewer.pads.problem(installed) {
                        (viewer.say)(note);
                    }
                }
                Some(_) => {}
                None => {
                    // The stream ended, so the connection is about to.
                    connection.closed().await;
                    return Ok(());
                }
            },
            _ = check.tick() => {
                if viewer.stopping() || link.silence() > SILENCE_LIMIT {
                    return Ok(());
                }
                let now = clock::now();
                if let Some(length) = viewer.options.length {
                    let first = lock(&viewer.stats).first_presented;
                    if first != 0 && now - first >= length.as_nanos() as u64 {
                        window::finish(viewer.window);
                    }
                }
                if viewer.paused() {
                    reported = (now, link.totals());
                } else if now - reported.0 >= REPORT_INTERVAL.as_nanos() as u64 {
                    let totals = link.totals();
                    let line = describe(viewer, link, reported, (now, totals));
                    (viewer.say)(&line);
                    reported = (now, totals);
                }
            }
        }
    }
}

fn describe(
    viewer: &Viewer,
    link: &Link,
    before: (Ns, link::Totals),
    now: (Ns, link::Totals),
) -> String {
    let recent = lock(&viewer.stats).take_recent();
    let seconds = (now.0 - before.0) as f64 / 1e9;
    let (p50, p95) = recent.delay();
    let sound = viewer.sound.as_ref().map_or(String::new(), |sound| {
        let sound = lock(sound);
        format!("   sound {:.0} ms, {} gaps", sound.level_ms(), sound.gaps())
    });
    let clock = lock(&link.clock);
    format!(
        "{:>3.0} fps {:>6.1} Mbit/s   delay {p50:>5.1} ms (95%: {p95:.1})   round trip {:.1} ms   \
         lost {:.1}%   keyframes {}   longest freeze {:.0} ms{sound}",
        recent.presented as f64 / seconds,
        (now.1.bytes - before.1.bytes) as f64 * 8.0 / seconds / 1e6,
        clock.round_trip.as_secs_f64() * 1e3,
        percent_lost(
            now.1.received - before.1.received,
            now.1.expected - before.1.expected
        ),
        recent.keyframes,
        recent.longest_freeze_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_rate_has_two_limits() {
        assert_eq!(frame_rate(90, None, false), 90);
        assert_eq!(frame_rate(90, Some(60), false), 60);
        assert_eq!(frame_rate(90, Some(144), true), 90);
        assert_eq!(frame_rate(90, Some(0), false), 1);
        assert_eq!(frame_rate(90, Some(10), true), 24);
    }
}
