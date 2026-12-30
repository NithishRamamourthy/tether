//! Captures and encodes the desktop.

use crate::desktop::{self, Follower};
use crate::shared::{Shared, lock};
use crate::{HostError, Result};
use media::capture::CaptureEvent;
use media::clock;
use media::encode::{Encoder, EncoderConfig, default_bitrate_mbps};
use media::{CapturedFrame, FrameTimes, Gpu, Look, MediaError, Size};
use proto::wire::Control;
use std::sync::atomic::Ordering::Relaxed;
use std::thread;
use std::time::{Duration, Instant};
use stream::pacing::{Debt, Pacer};
use stream::rate::Steps;
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::E_ACCESSDENIED;

const CAPTURE_TIMEOUT: Duration = Duration::from_millis(20);
/// A still picture is sent a few more times, because one frame's share of the bitrate may not
/// have been enough to make it sharp.
const REFINEMENTS: u32 = 12;
const REFINE_INTERVAL: Duration = Duration::from_millis(16);
/// Without a sign of life for this long, sending would only fill dead queues.
const SILENCE_LIMIT: Duration = Duration::from_millis(1500);
/// A keyframe is large, so do not answer a bad moment with many.
const KEYFRAME_INTERVAL: Duration = Duration::from_millis(30);
const RETRIES: u32 = 10;

/// Changes of the desktop and of the display's mode are over by then.
const SHUT_OUT_LIMIT: Duration = Duration::from_millis(1500);
/// A notice has room for 125 characters.
const SHUT_OUT: &str = "The other device is locked or asks for permission. To see that too, turn \
                        on \"Reach this device before sign-in\" there.";

const WINDOW_GONE: &str = "That window was closed, so you see the whole screen again.";
const NO_LOOK: &str = "The other device's graphics card cannot make this picture sharper or HDR. You see \
                       the usual one.";

pub fn run(shared: &Shared, say: &UnboundedSender<Control>) -> Result<()> {
    media::process::run_ahead_of_games();
    let _wifi = media::process::QuietWifi::start();
    let mut state = Stream::default();
    let mut door = Door::default();
    let mut failures = 0;
    while !shared.stopping() {
        let started = Instant::now();
        // On a thread of its own, because only a new one can always move to another desktop.
        let result = thread::scope(|scope| {
            let work = || {
                media::process::raise_priority()?;
                stream(shared, &mut state, &mut door, say)
            };
            let thread = thread::Builder::new().name("host picture".into());
            match thread.spawn_scoped(scope, work)?.join() {
                Ok(result) => result,
                Err(panic) => std::panic::resume_unwind(panic),
            }
        });
        let error = match result {
            Ok(End::Stopped) => break,
            Ok(End::Moved) => continue,
            Err(HostError::Media(MediaError::OtherRefresh)) => continue,
            Err(error) => error,
        };
        if matches!(error, HostError::Media(MediaError::WindowGone)) {
            shared.show_one_window(false);
            let _ = say.send(Control::OneWindow(false));
            let _ = say.send(Control::Notice(WINDOW_GONE.into()));
            continue;
        }
        if is_denied(&error) && desktop::is_out_of_reach() {
            // That can last, and ends without us.
            if door.look(true, Instant::now(), say) {
                shared.options.shut_out.store(true, Relaxed);
            }
            // The thread above does this while there is a picture.
            media::process::stay_awake(is_watched(shared));
            thread::sleep(Duration::from_millis(300));
            media::process::stay_awake(false);
            continue;
        }
        // A driver restart, or a display that went away, can pass.
        if started.elapsed() > Duration::from_secs(10) {
            failures = 0;
        }
        failures += 1;
        if failures > RETRIES {
            return Err(error);
        }
        thread::sleep(Duration::from_millis(300));
    }
    Ok(())
}

fn is_watched(shared: &Shared) -> bool {
    shared.silence().is_some_and(|t| t <= SILENCE_LIMIT)
}

fn is_denied(error: &HostError) -> bool {
    matches!(error, HostError::Media(MediaError::Windows(e)) if e.code() == E_ACCESSDENIED)
}

/// Tells the viewer once why the picture stands still while Windows shuts us out.
#[derive(Default)]
struct Door {
    shut: Option<Instant>,
    told: bool,
}

impl Door {
    /// Returns whether it told the viewer just now.
    fn look(&mut self, is_shut: bool, now: Instant, say: &UnboundedSender<Control>) -> bool {
        if !is_shut {
            *self = Self::default();
            return false;
        }
        let since = *self.shut.get_or_insert(now);
        // The service's agent gets in everywhere, so with it this has another cause.
        let tell = !self.told && now - since >= SHUT_OUT_LIMIT && !desktop::is_system();
        if tell {
            self.told = true;
            let _ = say.send(Control::Notice(SHUT_OUT.into()));
        }
        tell
    }
}

/// What outlives a restart of the pipeline.
#[derive(Default)]
struct Stream {
    /// Frame ids count up from 1 without gaps, so that the viewer notices a missing one.
    last_id: u32,
    last_keyframe: u32,
}

enum End {
    Stopped,
    /// Windows shows another desktop, and this thread cannot follow.
    Moved,
}

/// Runs until the session ends (`Ok`) or something breaks.
fn stream(
    shared: &Shared,
    state: &mut Stream,
    door: &mut Door,
    say: &UnboundedSender<Control>,
) -> Result<End> {
    // The capture reopens by itself, but only this thread's desktop is open to it.
    let mut desktop = Follower::default();
    if !desktop.follow() {
        // Rare, as nothing has used this thread yet. Do not try too often.
        thread::sleep(Duration::from_millis(50));
        return Ok(End::Moved);
    }
    let mut place = desktop.place();
    desktop::news(&format!("showing {place}"));
    let chosen = (shared.chosen(), shared.window());
    // Others may view the same display.
    let wanted_look = shared.look();
    let mut view = shared.view(wanted_look.hdr)?;
    let gpu = view.gpu().clone();
    let refresh_hz = view.refresh_hz();
    let wanted = shared.options.max_fps.unwrap_or(u32::MAX);
    let fps = refresh_hz
        .min(wanted)
        .min(u32::from(shared.start.max_fps))
        .max(1);
    let mut size = view.size();
    let mut max = limit(shared, size, fps);
    let mut steps = Steps::new(max, Instant::now());
    // It has to fit the pictures, so it is made for the first one.
    let mut encoder = None;
    let mut look = wanted_look;
    let mut successor: Option<Successor> = None;
    let mut must_start_over = true;
    // At the refresh rate the display sets the pace. A timer would only drift against it.
    let mut pacer = (fps < refresh_hz).then(|| Pacer::new(fps));
    let mut paced = fps;
    let mut awake = false;
    let mut debt = Debt::default();
    let mut last: Option<CapturedFrame> = None;
    let mut refinements = 0;
    let mut encoded_at = Instant::now();
    let mut keyframe_at: Option<Instant> = None;

    while !shared.stopping() {
        if (shared.chosen(), shared.window()) != chosen || shared.look() != wanted_look {
            return Ok(End::Moved);
        }
        if !desktop.follow() {
            desktop::news(&format!(
                "this thread cannot leave {place}, so a new one takes over"
            ));
            return Ok(End::Moved);
        }
        if desktop::is_system() {
            let now = desktop.place();
            if now != place {
                desktop::news(&format!("showing {now}"));
                place = now;
            }
        }
        let watched = is_watched(shared);
        if watched != awake {
            // While the viewer pauses, this machine may turn its screen off and sleep.
            media::process::stay_awake(watched);
            awake = watched;
        }
        if !watched {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        let wanted = shared.frame_rate(fps);
        if wanted != paced {
            paced = wanted;
            pacer = (wanted < refresh_hz).then(|| Pacer::new(wanted));
        }
        // Wait first and capture second, so that a late frame is always the newest one.
        if let Some(pacer) = &mut pacer {
            pacer.shift(shared.shift.swap(0, Relaxed));
            thread::sleep(pacer.wait(clock::now()));
        }
        if shared.frames.wait_for_room().is_none() {
            break;
        }
        let (bitrate, overhead) = {
            let rate = lock(&shared.rate);
            (rate.bitrate(), 100 + u64::from(rate.parity_percent()))
        };
        if let Some(bitrate) = steps.follow(bitrate, max, Instant::now())
            && successor.is_none()
            && encoder
                .as_mut()
                .is_some_and(|e: &mut Encoder| !e.set_bitrate(bitrate))
        {
            // Opening another takes a while, so the old one goes on until it is there.
            successor = Some(Successor::open(
                &gpu,
                config(shared, size, fps, bitrate, look),
            )?);
        }
        if let Some(next) = successor.take_if(|next| next.is_ready()) {
            let bitrate = next.bitrate;
            encoder = Some(match next.get(encoder.take()) {
                Some(encoder) => encoder,
                // The hardware may not have had room for both.
                None => Encoder::new(&gpu, &config(shared, size, fps, steps.current(), look))?,
            });
            must_start_over = true;
            if bitrate != steps.current() {
                successor = Some(Successor::open(
                    &gpu,
                    config(shared, size, fps, steps.current(), look),
                )?);
            }
        }
        let excess = debt.excess(steps.current(), Instant::now());
        if !excess.is_zero() {
            thread::sleep(excess);
        }

        let keyframe = must_start_over
            || (shared.needs_keyframe(state.last_keyframe)
                && keyframe_at.is_none_or(|at| at.elapsed() > KEYFRAME_INTERVAL));
        let timeout = if keyframe && last.is_some() {
            Duration::ZERO
        } else if refinements > 0 {
            REFINE_INTERVAL.saturating_sub(encoded_at.elapsed())
        } else {
            CAPTURE_TIMEOUT
        };
        let event = view.next_frame(timeout)?;
        if door.look(view.is_shut_out(), Instant::now(), say) {
            shared.options.shut_out.store(true, Relaxed);
        }
        let mut frame = match event {
            CaptureEvent::Frame(frame) => {
                refinements = REFINEMENTS;
                frame
            }
            CaptureEvent::Idle => match &last {
                Some(last)
                    if keyframe || (refinements > 0 && encoded_at.elapsed() >= REFINE_INTERVAL) =>
                {
                    refinements = refinements.saturating_sub(1);
                    let now = clock::now();
                    CapturedFrame {
                        times: FrameTimes {
                            composed: now,
                            captured: now,
                            ..Default::default()
                        },
                        ..last.clone()
                    }
                }
                _ => continue,
            },
            CaptureEvent::Resized(new_size) => {
                size = new_size;
                last = None;
                max = limit(shared, size, fps);
                successor = None;
                encoder = None;
                continue;
            }
        };
        if frame.hdr && !wanted_look.hdr {
            // From before this viewer joined. The next ones are not.
            continue;
        }
        if frame.hdr != look.hdr {
            encoder = None;
            successor = None;
            look.hdr = frame.hdr;
        }
        let encoder = match &mut encoder {
            Some(encoder) => encoder,
            empty => {
                let bitrate = steps.current().min(max);
                let new = match Encoder::new(&gpu, &config(shared, size, fps, bitrate, look)) {
                    Ok(new) => new,
                    Err(_) if look != Look::default() => {
                        shared.refuse_look(look);
                        let _ = say.send(Control::Notice(NO_LOOK.into()));
                        return Ok(End::Moved);
                    }
                    Err(error) => return Err(error.into()),
                };
                // Its first picture is a keyframe by itself.
                empty.insert(new)
            }
        };
        if let Some(pacer) = &mut pacer {
            pacer.captured(clock::now());
        }
        frame.id = u64::from(state.last_id) + 1;
        let encoded = encoder.encode(&frame, keyframe)?;
        encoded_at = Instant::now();
        last = Some(frame);
        must_start_over = false;
        state.last_id += 1;
        if encoded.keyframe {
            state.last_keyframe = state.last_id;
            keyframe_at = Some(encoded_at);
        }
        debt.add(encoded.data.len() as u64 * 8 * overhead / 105);
        if !shared.frames.push(encoded) {
            break;
        }
    }
    Ok(End::Stopped)
}

/// Sets and returns the most that the encoder may produce.
fn limit(shared: &Shared, size: Size, fps: u32) -> u64 {
    let max = shared.limit(shared.options.max_mbps, default_bitrate_mbps(size, fps));
    lock(&shared.rate).set_max(max);
    max
}

fn config(shared: &Shared, size: Size, fps: u32, bitrate_bps: u64, look: Look) -> EncoderConfig {
    EncoderConfig {
        codec: shared.start.codec.into(),
        size,
        fps,
        bitrate_bps,
        look,
    }
}

/// An encoder with another bitrate, which is opened beside the one in use. AMD's cannot change
/// theirs.
struct Successor {
    bitrate: u64,
    thread: thread::JoinHandle<media::Result<Encoder>>,
}

impl Successor {
    fn open(gpu: &Gpu, config: EncoderConfig) -> Result<Self> {
        let gpu = gpu.clone();
        Ok(Self {
            bitrate: config.bitrate_bps,
            thread: thread::Builder::new()
                .name("host next encoder".into())
                .spawn(move || Encoder::new(&gpu, &config))?,
        })
    }

    fn is_ready(&self) -> bool {
        self.thread.is_finished()
    }

    /// Closes the old one on the way, elsewhere, because that can take a while too.
    fn get(self, old: Option<Encoder>) -> Option<Encoder> {
        let new = self.thread.join().ok()?.ok();
        if new.is_some() {
            thread::spawn(move || drop(old));
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_machine_is_told_once_and_a_passing_change_never() {
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
        let (mut door, mut now) = (Door::default(), Instant::now());
        for _ in 0..3 {
            door.look(true, now, &say);
            door.look(true, now + SHUT_OUT_LIMIT / 2, &say);
            door.look(false, now + SHUT_OUT_LIMIT, &say);
            now += SHUT_OUT_LIMIT;
        }
        assert!(said.try_recv().is_err());
        for look in 0..9 {
            door.look(true, now + SHUT_OUT_LIMIT * look, &say);
        }
        assert_eq!(said.try_recv(), Ok(Control::Notice(SHUT_OUT.into())));
        assert!(said.try_recv().is_err());
        // It arrives whole.
        let notice = Control::Notice(SHUT_OUT.into());
        assert_eq!(Control::parse(&notice.encode()).unwrap(), notice);
    }
}
