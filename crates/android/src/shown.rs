//! This phone's screen on a PC. Android draws onto the encoder's surface and brings the sound;
//! Kotlin connects the two, and here they become what a session sends.
//!
//! The user begins it here, for one device, since Android asks every time anyway. So there is
//! nothing that a PC could ask for while nobody looks.

use crate::app::News;
use crate::encoder::{PhoneEncoder, Turning};
use crate::lock;
use crate::others::{Others, tell};
use crate::sound::Voice;
use ndk::native_window::NativeWindow;
use net::{Connection, DeviceId, Session};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use stream::clock::{self, Ns};
use stream::guest::Act;
use stream::hands::Hands;
use stream::picture::{EncodedFrame, Size};
use stream::serve::{self, Encoder, Input, Problem, Sound, Sources, Wish};
use stream::{SAMPLE_RATE, SLICE_FRAMES, Sample};

/// Letters stay sharp with this.
const USUAL_MBPS: u32 = 20;
/// The PC may have a faster display than any phone can encode for.
const MOST_FPS: u16 = 60;
/// No phone needs more to look sharp in a window, and many encoders stop there.
const LONGEST: u32 = 2560;
/// Pieces of sound that wait. Kotlin brings one every 10 ms. Older sound is of no use.
const MAX_WAITING: usize = 20;
const OVER: &str = "The phone no longer shows its screen.";
const NOT_NOW: &str = "The phone does not show its screen to this device. On the phone, open Tether, \
                       Settings, and there \"Show this screen\".";

/// Two samples for each moment, and when the last of them was recorded.
type Piece = (Vec<Sample>, Ns);

/// From the user's yes until the end of the recording. PCs may come and go meanwhile.
struct Live {
    to: DeviceId,
    turning: Turning,
    /// Where Android is to draw, until Kotlin has taken it.
    surface: Mutex<Option<NativeWindow>>,
    sound: Mutex<Option<SyncSender<Piece>>>,
    /// Why it does not go on.
    problem: Mutex<Option<Problem>>,
    /// The PC that looks now.
    viewer: Mutex<Option<Connection>>,
    /// There is one encoder, so the one before has to be gone first.
    turn: tokio::sync::Mutex<()>,
}

impl Live {
    fn check(&self) -> Result<(), Problem> {
        lock(&self.problem).clone().map_or(Ok(()), Err)
    }
}

#[derive(Default)]
pub struct Shown(Mutex<Option<Arc<Live>>>);

impl Shown {
    fn live(&self) -> Option<Arc<Live>> {
        lock(&self.0).clone()
    }

    pub fn begin(&self, to: DeviceId, size: Size) {
        self.end(None);
        *lock(&self.0) = Some(Arc::new(Live {
            to,
            turning: Turning::new(fit(size)),
            surface: Mutex::default(),
            sound: Mutex::default(),
            problem: Mutex::default(),
            viewer: Mutex::default(),
            turn: tokio::sync::Mutex::default(),
        }));
    }

    pub fn turned(&self, size: Size) {
        if let Some(live) = self.live() {
            live.turning.set(fit(size));
        }
    }

    /// `why` is for the user of the PC.
    pub fn end(&self, why: Option<&str>) {
        if let Some(live) = lock(&self.0).take() {
            *lock(&live.problem) = Some(why.unwrap_or(OVER).into());
        }
    }

    /// The newest surface to draw on, once.
    pub fn surface(&self) -> Option<NativeWindow> {
        lock(&self.live()?.surface).take()
    }

    /// Takes 16-bit sound of 48 kHz, left and right in turn.
    pub fn sound(&self, samples: &[i16]) {
        let Some(live) = self.live() else { return };
        if let Some(sound) = &*lock(&live.sound) {
            let pairs = samples.as_chunks::<2>().0.iter();
            let samples = pairs.map(|pair| pair.map(|s| f32::from(s) / 32768.0));
            // If it is full, nobody listens fast enough, and later sound matters more.
            let _ = sound.try_send((samples.collect(), clock::now()));
        }
    }

    /// Serves a paired device, if the user shows the screen to that one.
    pub fn let_in(&self, mut session: Session, others: &Arc<Others>, news: &News) {
        let live = self.live().filter(|live| live.to == session.device.id);
        let (others, news) = (others.clone(), news.clone());
        tokio::spawn(async move {
            let Some(live) = live else {
                return serve::fail(&mut session, NOT_NOW).await;
            };
            // It has come back, perhaps before the old connection was given up.
            if let Some(old) = lock(&live.viewer).replace(session.connection.clone()) {
                old.close(0u32.into(), b"");
            }
            let _turn = live.turn.lock().await;
            news.tell(&["watched", "yes"]);
            let input = input(session.device.id, others, news.clone());
            let _ = serve::serve(session, sources(&live, &news, input)).await;
            *lock(&live.sound) = None;
            news.tell(&["watched", "no"]);
        });
    }
}

/// A mouse on the picture works as a finger here, if the user also allows that.
fn input(id: DeviceId, others: Arc<Others>, news: News) -> Box<dyn FnMut(Input) + Send> {
    let mut hands = Hands::default();
    Box::new(move |input| {
        let hand = match input {
            Input::Event(event) if others.may(id) => hands.take(event),
            Input::Event(_) => None,
            Input::LetGo => hands.take(proto::wire::InputEvent::ReleaseAll),
        };
        if let Some(hand) = hand {
            tell(&news, Act::Hand(hand));
        }
    })
}

fn sources(live: &Arc<Live>, news: &News, input: Box<dyn FnMut(Input) + Send>) -> Sources {
    let (at_video, video_news) = (live.clone(), news.clone());
    let video = move |wish: &Wish| {
        let wish = Wish {
            max_fps: wish.max_fps.min(MOST_FPS),
            ..*wish
        };
        let live = at_video.clone();
        let place = move |surface, size: Size| {
            *lock(&live.surface) = Some(surface);
            let [width, height] = [size.width, size.height].map(|side| side.to_string());
            video_news.tell(&["draw", &width, &height, &wish.max_fps.to_string()]);
            Ok(())
        };
        let encoder = PhoneEncoder::new(&wish, at_video.turning.clone(), place)?;
        let live = at_video;
        Ok(Box::new(Watched { encoder, live }) as Box<dyn Encoder>)
    };
    let (at_sound, sound_news) = (live.clone(), news.clone());
    let sound = move || {
        let voice = Voice::new(opusic_sys::OPUS_APPLICATION_RESTRICTED_LOWDELAY);
        let voice = voice.ok_or("This phone cannot encode sound.")?;
        let (sender, pieces) = sync_channel(MAX_WAITING);
        *lock(&at_sound.sound) = Some(sender);
        sound_news.tell(&["hear"]);
        Ok(Box::new(Slices {
            pieces,
            voice,
            waiting: Vec::new(),
            until: 0,
        }) as Box<dyn Sound>)
    };
    Sources {
        video: Some(Box::new(video)),
        sound: Some(Box::new(sound)),
        input: Some(input),
        usual_mbps: USUAL_MBPS,
        max_mbps: None,
    }
}

/// The size to encode for a screen of this size.
fn fit(size: Size) -> Size {
    let longest = size.width.max(size.height).max(1);
    let side = |side: u32| match longest > LONGEST {
        true => (u64::from(side) * u64::from(LONGEST) / u64::from(longest)) as u32,
        false => side,
    };
    Size {
        width: side(size.width),
        height: side(size.height),
    }
}

/// Ends the session with a reason when Android has stopped drawing.
struct Watched {
    encoder: PhoneEncoder,
    live: Arc<Live>,
}

impl Encoder for Watched {
    fn next(&mut self, keyframe: bool, wait: Duration) -> Result<Option<EncodedFrame>, Problem> {
        self.live.check()?;
        self.encoder.next(keyframe, wait)
    }

    fn set_bitrate(&mut self, bitrate: u64) {
        self.encoder.set_bitrate(bitrate);
    }
}

/// Cuts what Android brings into slices.
struct Slices {
    pieces: Receiver<Piece>,
    voice: Voice,
    waiting: Vec<Sample>,
    /// When the last sample in `waiting` was recorded.
    until: Ns,
}

impl Sound for Slices {
    fn next(&mut self, wait: Duration) -> Result<Option<(Vec<u8>, Ns)>, Problem> {
        if self.waiting.len() < SLICE_FRAMES {
            match self.pieces.recv_timeout(wait) {
                Ok((samples, at)) => {
                    self.waiting.extend(samples);
                    self.until = at;
                }
                Err(RecvTimeoutError::Timeout) => {}
                // The session ends.
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(wait),
            }
            if self.waiting.len() < SLICE_FRAMES {
                return Ok(None);
            }
        }
        let time = self
            .until
            .saturating_sub(self.waiting.len() as Ns * 1_000_000_000 / Ns::from(SAMPLE_RATE));
        let slice: Vec<_> = self.waiting.drain(..SLICE_FRAMES).collect();
        Ok(self.voice.encode(&slice).map(|data| (data, time.max(1))))
    }
}
