//! A host for devices without a desktop: the phone shows its screen or camera, or lets itself be
//! heard. Where pictures and sound come from is behind [`Encoder`] and [`Sound`].
//!
//! It answers a session as a PC does, so the PC looks at a phone with its usual viewer.
//!
//! ```text
//! video thread:    Encoder -> Handoff
//! send thread:     Handoff -> packets and parity -> UDP
//! sound thread:    Sound -> UDP
//! receive thread:  UDP -> reports -> bitrate, parity, keyframes
//!                      -> input -> `input`
//! ```

use crate::clock::Ns;
use crate::lock;
use crate::order::Inbox;
use crate::outgoing::{Outgoing, SoundPackets};
use crate::pacing::Debt;
use crate::picture::{EncodedFrame, Size};
use crate::rate::Steps;
use net::media::{MediaReceiver, Role};
use net::{Session, control};
use proto::packet::Kind;
use proto::wire::{Control, InputEvent, InputPacket, Report, Start, VideoCodec};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::timeout;

/// For what the viewer has to say first.
pub const START_LIMIT: Duration = Duration::from_secs(5);
/// For a last message to arrive. The viewer then closes.
pub const FAREWELL: Duration = Duration::from_secs(2);
/// How soon a thread notices the end of the session.
const WAIT: Duration = Duration::from_millis(50);
/// Without a sign of life for this long, sending would only fill dead queues.
const SILENCE_LIMIT: Duration = Duration::from_millis(1500);
/// Let go of all keys if the viewer is silent for this long. It reports 40 times a second.
const RELEASE_AFTER: Duration = Duration::from_millis(700);
/// A keyframe is large, so do not answer a bad moment with many.
const KEYFRAME_INTERVAL: Duration = Duration::from_millis(30);

/// Why there is no picture, in words for the other device's user.
pub type Problem = String;

/// What the encoder should produce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wish {
    pub codec: VideoCodec,
    /// The viewer's refresh rate.
    pub max_fps: u16,
    pub bitrate: u64,
}

/// Compresses pictures that it gets by itself, as a phone's encoder does from its input surface.
///
/// Every picture needs the one before it. So it may leave out pictures before it compresses them,
/// but has to hand over every one that it has compressed. The first is a keyframe.
pub trait Encoder {
    /// The next compressed picture, or `None` if there is no new one within `wait`. With
    /// `keyframe`, one that needs no other follows soon. Its id and the time when it was encoded
    /// are up to the caller.
    fn next(&mut self, keyframe: bool, wait: Duration) -> Result<Option<EncodedFrame>, Problem>;

    /// Bits a second from now on.
    fn set_bitrate(&mut self, bitrate: u64);
}

/// Sound that is compressed already: Opus, 48 kHz, stereo, 5 ms for each slice.
pub trait Sound {
    /// The next slice and when it was recorded, or `None` if there is none within `wait`.
    fn next(&mut self, wait: Duration) -> Result<Option<(Vec<u8>, Ns)>, Problem>;
}

type MakeEncoder = Box<dyn FnOnce(&Wish) -> Result<Box<dyn Encoder>, Problem> + Send>;
type MakeSound = Box<dyn FnOnce() -> Result<Box<dyn Sound>, Problem> + Send>;

/// What a session shows. The sources are made and used on their own threads.
pub struct Sources {
    /// `None` for sound alone.
    pub video: Option<MakeEncoder>,
    /// Used only if the viewer wants sound.
    pub sound: Option<MakeSound>,
    /// `None` ignores the viewer's input. [`Input::LetGo`] comes when it falls silent, and last.
    pub input: Option<Box<dyn FnMut(Input) + Send>>,
    /// Bits a second that suit the picture, in Mbit/s.
    pub usual_mbps: u32,
    /// Below what the viewer asks for.
    pub max_mbps: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Event(InputEvent),
    /// Release every key, button and finger.
    LetGo,
}

/// Reads what the viewer wants, which is always the first message.
pub async fn start_of(session: &mut Session) -> net::Result<Start> {
    let first = timeout(START_LIMIT, control::receive(&mut session.control.1))
        .await
        .map_err(|_| net::Error::Unreachable)??;
    match first {
        Control::Start(start) => Ok(start),
        _ => Err(net::Error::Protocol),
    }
}

/// Tells the viewer why it ends, and gives it time to close.
pub async fn fail(session: &mut Session, why: &str) {
    let _ = control::send(&mut session.control.0, &Control::Failed(why.into())).await;
    let _ = timeout(FAREWELL, session.connection.closed()).await;
}

struct StopOnDrop(Arc<Outgoing>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Serves one viewer until either side closes the connection, or a source fails.
///
/// The caller has checked that this device may see what `sources` shows.
pub async fn serve(mut session: Session, sources: Sources) -> net::Result<()> {
    let result = run(&mut session, sources).await;
    session.connection.close(0u32.into(), b"");
    result
}

async fn run(session: &mut Session, sources: Sources) -> net::Result<()> {
    let start = start_of(session).await?;
    if start.second_monitor.is_some() {
        fail(session, "This device cannot open a second monitor.").await;
        return Ok(());
    }
    let (sender, receiver) = net::media::open(session, Role::Host, None)?;
    let port = sender.port()?;
    let out = Arc::new(Outgoing::new(start, sender));
    let stop = StopOnDrop(out.clone());
    let (say, mut to_say) = unbounded_channel();
    let mut threads = Vec::new();
    let Sources {
        video: make_video,
        sound: make_sound,
        input,
        usual_mbps,
        max_mbps,
    } = sources;
    threads.push(spawn("receive", &out, &say, move |out| {
        receive(out, receiver, input)
    })?);
    threads.push(spawn("send", &out, &say, |out| {
        crate::send::run(out).map_err(|error| error.to_string())
    })?);
    if let Some(make) = make_video {
        threads.push(spawn("video", &out, &say, move |out| {
            video(out, make, out.limit(max_mbps, usual_mbps))
        })?);
    }
    if let Some(make) = make_sound.filter(|_| start.audio) {
        let say_more = say.clone();
        threads.push(spawn("sound", &out, &say, move |out| {
            // Missing sound is no reason to end the session.
            if let Err(problem) = sound(out, make) {
                let _ = say_more.send(Control::Notice(problem));
            }
            Ok(())
        })?);
    }
    let mut result = control::send(&mut session.control.0, &Control::Started { port }).await;
    // Reading a message must not be cut short, so this one future lives as long as the stream.
    let receive = &mut session.control.1;
    let requests = async { while control::receive(receive).await.is_ok() {} };
    tokio::pin!(requests);
    while result.is_ok() {
        tokio::select! {
            _ = session.connection.closed() => break,
            () = &mut requests => break,
            Some(message) = to_say.recv() => {
                result = control::send(&mut session.control.0, &message).await;
                if matches!(message, Control::Failed(_)) {
                    let _ = timeout(FAREWELL, session.connection.closed()).await;
                    break;
                }
            }
        }
    }
    drop(stop);
    let _ = tokio::task::spawn_blocking(move || {
        for thread in threads {
            let _ = thread.join();
        }
    })
    .await;
    // A lost connection is how every session ends.
    Ok(())
}

/// Tells the viewer, and with that ends the session, if a thread panics.
struct EndOnPanic(UnboundedSender<Control>);

impl Drop for EndOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.0.send(Control::Failed("internal error".into()));
        }
    }
}

fn spawn(
    name: &str,
    out: &Arc<Outgoing>,
    say: &UnboundedSender<Control>,
    body: impl FnOnce(&Outgoing) -> Result<(), Problem> + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    let (out, say) = (out.clone(), say.clone());
    std::thread::Builder::new()
        .name(format!("host {name}"))
        .spawn(move || {
            let _end = EndOnPanic(say.clone());
            if let Err(problem) = body(&out) {
                let _ = say.send(Control::Failed(problem));
            }
        })
}

fn receive(
    out: &Outgoing,
    mut receiver: MediaReceiver,
    mut input: Option<Box<dyn FnMut(Input) + Send>>,
) -> Result<(), Problem> {
    let words = |error: net::Error| error.to_string();
    receiver.set_timeout(WAIT).map_err(words)?;
    let mut inbox = Inbox::default();
    let mut holds = false;
    while !out.stopping() {
        let Some(packet) = receiver.receive().map_err(words)? else {
            if holds && out.silence().is_some_and(|t| t > RELEASE_AFTER) {
                holds = false;
                if let Some(input) = &mut input {
                    input(Input::LetGo);
                }
            }
            continue;
        };
        out.heard_now();
        // The peer is paired, but a malformed message is still only ignored.
        match packet.kind {
            Kind::Report => {
                if let Ok(report) = Report::parse(packet.payload) {
                    out.reported(&report);
                    out.send_status();
                }
            }
            Kind::Input => {
                if let Ok(packet) = InputPacket::parse(packet.payload) {
                    for &event in inbox.accept(&packet) {
                        if let Some(input) = &mut input {
                            input(Input::Event(event));
                            holds = true;
                        }
                    }
                    out.next_input.store(inbox.next, Relaxed);
                    out.send_status();
                }
            }
            _ => {}
        }
    }
    if let Some(input) = &mut input {
        input(Input::LetGo);
    }
    Ok(())
}

fn video(out: &Outgoing, make: MakeEncoder, max: u64) -> Result<(), Problem> {
    lock(&out.rate).set_max(max);
    let mut steps = Steps::new(max, Instant::now());
    let mut encoder = make(&Wish {
        codec: out.start.codec,
        max_fps: out.start.max_fps,
        bitrate: max,
    })?;
    let mut debt = Debt::default();
    // Frame ids count up from 1 without gaps, so that the viewer notices a missing one.
    let (mut last_id, mut last_keyframe) = (0u32, 0u32);
    // Pictures were thrown away, or none has been sent.
    let mut must_start_over = true;
    let mut keyframe_at: Option<Instant> = None;
    while !out.stopping() {
        let waits = out.silence().is_none_or(|t| t > SILENCE_LIMIT);
        if !waits && out.frames.wait_for_room().is_none() {
            break;
        }
        let (bitrate, overhead) = {
            let rate = lock(&out.rate);
            (rate.bitrate(), 100 + u64::from(rate.parity_percent()))
        };
        if let Some(bitrate) = steps.follow(bitrate, max, Instant::now()) {
            encoder.set_bitrate(bitrate);
        }
        std::thread::sleep(debt.excess(steps.current(), Instant::now()));
        let keyframe = !waits
            && (must_start_over || out.needs_keyframe(last_keyframe))
            && keyframe_at.is_none_or(|at| at.elapsed() > KEYFRAME_INTERVAL);
        if keyframe {
            keyframe_at = Some(Instant::now());
        }
        let Some(mut frame) = encoder.next(keyframe, WAIT)? else {
            continue;
        };
        // Nobody can use what follows a missing picture.
        if waits || (must_start_over && !frame.keyframe) {
            must_start_over = true;
            continue;
        }
        if !fits(frame.size) {
            return Err("The picture is too large to be sent.".into());
        }
        must_start_over = false;
        last_id += 1;
        frame.id = last_id.into();
        frame.times.encoded = crate::clock::now();
        if frame.keyframe {
            last_keyframe = last_id;
        }
        debt.add(frame.data.len() as u64 * 8 * overhead / 105);
        if !out.frames.push(frame) {
            break;
        }
    }
    Ok(())
}

/// The header has 16 bits for each side.
fn fits(size: Size) -> bool {
    [size.width, size.height]
        .iter()
        .all(|side| (1..=u32::from(u16::MAX)).contains(side))
}

fn sound(out: &Outgoing, make: MakeSound) -> Result<(), Problem> {
    let mut source = make()?;
    let mut packets = SoundPackets::default();
    while !out.stopping() {
        if let Some((slice, time)) = source.next(WAIT)?
            && out.silence().is_some_and(|t| t <= SILENCE_LIMIT)
        {
            packets.send(out, slice, time);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
