//! Captures and encodes the desktop.

use crate::desktop::{self, Follower};
use crate::rate::Steps;
use crate::shared::{Shared, lock};
use crate::{HostError, Result};
use media::capture::{CaptureEvent, Capturer};
use media::clock::{self, Ns};
use media::encode::{Encoder, EncoderConfig, default_bitrate_mbps};
use media::{CapturedFrame, Codec, FrameTimes, Gpu, MediaError, Size};
use proto::wire::{Control, VideoCodec};
use std::sync::atomic::Ordering::Relaxed;
use std::thread;
use std::time::{Duration, Instant};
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
/// How far the encoder may overshoot before frames are skipped.
const MAX_DEBT: Duration = Duration::from_millis(50);
const RETRIES: u32 = 10;

/// Changes of the desktop and of the display's mode are over by then.
const SHUT_OUT_LIMIT: Duration = Duration::from_millis(1500);
/// A notice has room for 125 characters.
const SHUT_OUT: &str = "The other device is locked or asks for permission. To see that too, turn \
                        on \"Reach this device before sign-in\" there.";

pub fn run(shared: &Shared, say: &UnboundedSender<Control>) -> Result<()> {
    media::process::stay_awake();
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
            Err(error) => error,
        };
        if is_denied(&error) && desktop::is_out_of_reach() {
            // That can last, and ends without us.
            if door.look(true, Instant::now(), say) {
                shared.options.shut_out.store(true, Relaxed);
            }
            thread::sleep(Duration::from_millis(300));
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
    let gpu = Gpu::of(&shared.source()?)?;
    let mut capturer = Capturer::new(&gpu)?;
    let refresh_hz = capturer.refresh_hz().max(1);
    let wanted = shared.options.max_fps.unwrap_or(u32::MAX);
    let fps = refresh_hz
        .min(wanted)
        .min(u32::from(shared.start.max_fps))
        .max(1);
    let mut size = capturer.size();
    let mut max = limit(shared, size, fps);
    let mut steps = Steps::new(max, Instant::now());
    let mut encoder = Some(create(&gpu, shared, size, fps, steps.current())?);
    let mut must_start_over = true;
    // At the refresh rate the display sets the pace. A timer would only drift against it.
    let mut pacer = (fps < refresh_hz).then(|| Pacer::new(fps));
    let mut debt = Debt::default();
    let mut last: Option<CapturedFrame> = None;
    let mut refinements = 0;
    let mut encoded_at = Instant::now();
    let mut keyframe_at: Option<Instant> = None;

    while !shared.stopping() {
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
        if shared.silence().is_none_or(|t| t > SILENCE_LIMIT) {
            thread::sleep(Duration::from_millis(2));
            continue;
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
            && !encoder.as_mut().is_some_and(|e| e.set_bitrate(bitrate))
        {
            // Free the old hardware session before opening another.
            drop(encoder.take());
            encoder = Some(create(&gpu, shared, size, fps, bitrate)?);
            must_start_over = true;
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
        let event = capturer.next_frame(timeout)?;
        if door.look(capturer.is_shut_out(), Instant::now(), say) {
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
                        texture: last.texture.clone(),
                        times: FrameTimes {
                            composed: now,
                            captured: now,
                            ..Default::default()
                        },
                        ..*last
                    }
                }
                _ => continue,
            },
            CaptureEvent::Resized(new_size) => {
                size = new_size;
                last = None;
                max = limit(shared, size, fps);
                drop(encoder.take());
                encoder = Some(create(&gpu, shared, size, fps, steps.current().min(max))?);
                must_start_over = true;
                continue;
            }
        };
        let Some(encoder) = &mut encoder else {
            break;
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
    let own = shared.options.max_mbps;
    let theirs = Some(u32::from(shared.start.max_mbps)).filter(|&mbps| mbps > 0);
    let mbps = match (own, theirs) {
        (Some(a), Some(b)) => a.min(b),
        (Some(limit), None) | (None, Some(limit)) => limit,
        (None, None) => default_bitrate_mbps(size, fps),
    };
    let max = u64::from(mbps.clamp(3, 500)) * 1_000_000;
    lock(&shared.rate).set_max(max);
    max
}

fn create(gpu: &Gpu, shared: &Shared, size: Size, fps: u32, bitrate_bps: u64) -> Result<Encoder> {
    let config = EncoderConfig {
        codec: match shared.start.codec {
            VideoCodec::Hevc => Codec::Hevc,
            VideoCodec::Av1 => Codec::Av1,
        },
        size,
        fps,
        bitrate_bps,
    };
    Ok(Encoder::new(gpu, &config)?)
}

/// Spaces captures when the wanted rate is below the refresh rate.
struct Pacer {
    period: Ns,
    due: Ns,
}

impl Pacer {
    fn new(fps: u32) -> Self {
        Self {
            period: 1_000_000_000 / Ns::from(fps.max(1)),
            due: 0,
        }
    }

    /// Moves all captures from now on, so that they suit the viewer's display.
    fn shift(&mut self, by: i32) {
        self.due = self.due.saturating_add_signed(by.into());
    }

    fn wait(&self, now: Ns) -> Duration {
        Duration::from_nanos(self.due.saturating_sub(now))
    }

    /// Keeps the average rate, but does not make up for time lost while the screen was still.
    fn captured(&mut self, now: Ns) {
        let next = self.due + self.period;
        self.due = if next < now { now + self.period } else { next };
    }
}

/// Bits sent ahead of the bitrate. Encoders overshoot, and a keyframe always does.
#[derive(Default)]
struct Debt {
    bits: f64,
    at: Option<Instant>,
}

impl Debt {
    fn add(&mut self, bits: u64) {
        self.bits += bits as f64;
    }

    /// How long to pause so that the debt is acceptable again.
    fn excess(&mut self, bps: u64, now: Instant) -> Duration {
        // Encoders miss their target by a tenth or so without harm.
        let bps = bps as f64 * 1.25;
        if let Some(at) = self.at.replace(now) {
            self.bits = (self.bits - (now - at).as_secs_f64() * bps).max(0.0);
        }
        Duration::from_secs_f64(self.bits / bps.max(1.0)).saturating_sub(MAX_DEBT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debt_allows_a_keyframe_but_not_a_lasting_excess() {
        let (mut debt, mut now) = (Debt::default(), Instant::now());
        debt.excess(10_000_000, now);
        debt.add(500_000); // 40 ms at 12.5 Mbit/s
        assert_eq!(debt.excess(10_000_000, now), Duration::ZERO);
        let mut paused = Duration::ZERO;
        for _ in 0..90 {
            debt.add(222_222); // 20 Mbit/s at 90 fps
            let pause = debt.excess(10_000_000, now);
            paused += pause;
            now += pause + Duration::from_nanos(11_111_111);
        }
        assert!(paused > Duration::from_millis(500), "{paused:?}");
    }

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

    #[test]
    fn the_pacer_keeps_the_average_and_does_not_catch_up() {
        let mut pacer = Pacer::new(100);
        pacer.captured(1_000_000_000);
        assert_eq!(pacer.due, 1_010_000_000);
        pacer.captured(1_012_000_000);
        assert_eq!(pacer.due, 1_020_000_000);
        pacer.captured(5_000_000_000);
        assert_eq!(pacer.due, 5_010_000_000);
        pacer.shift(-3_000_000);
        pacer.captured(5_007_100_000);
        assert_eq!(pacer.due, 5_017_000_000);
    }
}
