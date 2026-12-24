//! Runs host and viewer on one machine, on the same threads and devices as the app.
//!
//! host thread:   capture -> encode -> [`Handoff`]
//! viewer thread: [`Handoff`] -> decode -> present, plus the stream window
//! motion thread: animates the desktop
//! main thread:   keeps time and collects the results

use crate::args::{Options, default_bitrate_mbps};
use crate::error::{BenchError, Result};
use crate::handoff::{Handoff, Taken};
use crate::motion::{self, Drawn};
use crate::report::{self, Context, Holds};
use crate::stats::{self, Outcome, Row};
use crate::window::{Layout, Window};
use media::capture::{CaptureEvent, Capturer};
use media::clock::{self, Ns};
use media::decode::Decoder;
use media::encode::{Encoder, EncoderConfig};
use media::present::Presenter;
use media::{DecodedFrame, EncodedFrame, FrameTimes, Gpu, Size};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

/// One frame waiting and one more, so that a viewer that fell behind can decode both and
/// show only the newer one. Beyond that the host waits instead of capturing.
const MAX_PENDING: usize = 2;
const CAPTURE_TIMEOUT: Duration = Duration::from_millis(50);
/// Longest time between two looks at the window's messages.
const PUMP_INTERVAL: Duration = Duration::from_millis(5);
/// Longest wait for the display before looking for a newer frame again.
const READY_INTERVAL: Duration = Duration::from_millis(1);
const START_LIMIT: Duration = Duration::from_secs(15);
const STOP_LIMIT: Duration = Duration::from_secs(5);

struct Shared {
    stop: AtomicBool,
    /// When the first frame was presented; zero before that.
    first_presented: AtomicU64,
    handoff: Handoff<EncodedFrame>,
}

impl Shared {
    fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            first_presented: AtomicU64::new(0),
            handoff: Handoff::new(MAX_PENDING),
        }
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Ends the run when a thread ends for any reason, including a panic.
struct StopOnExit<'a>(&'a Shared);

impl Drop for StopOnExit<'_> {
    fn drop(&mut self) {
        self.0.stop();
        self.0.handoff.close();
    }
}

struct HostReport {
    gpu: String,
    size: Size,
    refresh_hz: u32,
    fps: u32,
    bitrate_mbps: u32,
    /// Every frame as it was encoded. The viewer's half is filled in afterwards.
    rows: Vec<Row>,
    /// When a capture was held back, and for how long.
    holds: Vec<(Ns, Duration)>,
    resizes: usize,
}

/// What the viewer did with one frame.
struct Shown {
    id: u64,
    decoded: Ns,
    /// `None` if a newer frame was presented instead.
    presented: Option<Ns>,
}

pub fn run(options: Options) -> Result<()> {
    if let Some(path) = &options.csv {
        check_folder(path)?;
    }
    prepare_process()?;

    let shared = Arc::new(Shared::new());
    let motion = if options.motion {
        Some(start_motion(&shared, options.display)?)
    } else {
        None
    };
    // From here on every early return must stop the threads that already run.
    let _stop = StopOnExit(&shared);
    let host = start("host", &shared, &options, run_host)?;
    let viewer = start("viewer", &shared, &options, run_viewer)?;

    let timed_out = !keep_time(&shared, &options);
    let ended = clock::now();
    shared.stop();
    let motion_done = || motion.as_ref().is_none_or(JoinHandle::is_finished);
    let deadline = Instant::now() + STOP_LIMIT;
    while !(host.is_finished() && viewer.is_finished() && motion_done()) {
        if Instant::now() >= deadline {
            // Returning ends the process, and with it the thread that is stuck in a driver.
            return Err(BenchError::Run(format!(
                "a thread did not stop within {} s",
                STOP_LIMIT.as_secs()
            )));
        }
        thread::sleep(Duration::from_millis(5));
    }

    let (host, viewer) = (finish("host", host), finish("viewer", viewer));
    let motion = motion.map(|m| finish("motion", m)).transpose();
    let (host, viewer, motion) = match (host, viewer, motion) {
        (Ok(host), Ok(viewer), Ok(motion)) => (host, viewer, motion),
        (host, viewer, motion) => {
            let errors = [host.err(), viewer.err(), motion.err()];
            let errors: Vec<String> = errors.into_iter().flatten().collect();
            return Err(BenchError::Run(errors.join("; ")));
        }
    };
    if timed_out {
        return Err(BenchError::Run(format!(
            "no frame was presented within {} s",
            START_LIMIT.as_secs()
        )));
    }
    publish(&options, &shared, host, viewer, motion, ended)
}

/// Process-wide settings that the app will use too.
pub fn prepare_process() -> Result<()> {
    // SAFETY: plain calls without pointers. Windows undoes the timer setting at exit.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        timeBeginPeriod(1);
    }
    Ok(())
}

fn raise_priority() -> Result<()> {
    // SAFETY: the pseudo handle of the current thread is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST)? };
    Ok(())
}

fn start<T: Send + 'static>(
    name: &str,
    shared: &Arc<Shared>,
    options: &Options,
    body: fn(&Shared, &Options) -> Result<T>,
) -> Result<JoinHandle<Result<T>>> {
    let (shared, options) = (shared.clone(), options.clone());
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _stop = StopOnExit(&shared);
            raise_priority()?;
            body(&shared, &options)
        })
        .map_err(BenchError::Spawn)
}

/// Returns once the motion window is visible, so that a fullscreen stream opens above it.
fn start_motion(shared: &Arc<Shared>, display: u32) -> Result<JoinHandle<Result<Drawn>>> {
    let shared = shared.clone();
    let (shown, is_shown) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("motion".into())
        .spawn(move || {
            let _stop = StopOnExit(&shared);
            let on_shown = move || {
                let _ = shown.send(());
            };
            motion::run(display, on_shown, || shared.stopping())
        })
        .map_err(BenchError::Spawn)?;
    // If the thread fails, its error is reported when it is joined.
    let _ = is_shown.recv_timeout(STOP_LIMIT);
    Ok(thread)
}

/// Waits until the time is up or a thread stops the run. Returns false if nothing was
/// presented in time.
fn keep_time(shared: &Shared, options: &Options) -> bool {
    let started = Instant::now();
    let length = seconds(options.warmup) + seconds(options.seconds);
    while !shared.stopping() {
        let first = shared.first_presented.load(Ordering::Relaxed);
        if first == 0 && started.elapsed() > START_LIMIT {
            return false;
        }
        if first != 0 && clock::now() >= first + length {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

fn seconds(n: u32) -> Ns {
    Ns::from(n) * 1_000_000_000
}

/// Joins a finished thread, turning a panic into an error message.
fn finish<T>(name: &str, thread: JoinHandle<Result<T>>) -> std::result::Result<T, String> {
    match thread.join() {
        Ok(result) => result.map_err(|error| format!("{name}: {error}")),
        Err(panic) => {
            let message = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("unknown cause");
            Err(format!("{name} thread panicked: {message}"))
        }
    }
}

fn run_host(shared: &Shared, options: &Options) -> Result<HostReport> {
    let gpu = Gpu::for_display(options.display)?;
    let mut capturer = Capturer::new(&gpu)?;
    let refresh_hz = capturer.refresh_hz().max(1);
    let fps = options.fps.map_or(refresh_hz, |fps| fps.min(refresh_hz));
    let bitrate_mbps = |size| {
        options
            .bitrate_mbps
            .unwrap_or_else(|| default_bitrate_mbps(size, fps))
    };
    let create_encoder = |size| {
        let config = EncoderConfig {
            codec: options.codec,
            size,
            fps,
            bitrate_bps: u64::from(bitrate_mbps(size)) * 1_000_000,
        };
        Encoder::new(&gpu, &config)
    };

    let mut size = capturer.size();
    let mut encoder = create_encoder(size)?;
    let mut force_keyframe = true;
    // At the refresh rate the display sets the pace. A timer would only drift against it.
    let mut pacer = (fps < refresh_hz).then(|| Pacer::new(fps));
    let mut rows = Vec::new();
    let mut holds = Vec::new();
    let mut resizes = 0;

    while !shared.stopping() {
        // Wait first and capture second, so that a late frame is always the newest one.
        if let Some(pacer) = &pacer {
            thread::sleep(pacer.wait(clock::now()));
        }
        match shared.handoff.wait_for_room() {
            None => break,
            Some(Duration::ZERO) => {}
            Some(waited) => holds.push((clock::now(), waited)),
        }
        match capturer.next_frame(CAPTURE_TIMEOUT)? {
            CaptureEvent::Idle => {}
            CaptureEvent::Resized(new_size) => {
                // Free the old hardware session before opening another.
                #[allow(clippy::drop_non_drop)] // Remove once T3 gives it a destructor.
                drop(encoder);
                encoder = create_encoder(new_size)?;
                size = new_size;
                force_keyframe = true;
                resizes += 1;
            }
            CaptureEvent::Frame(frame) => {
                if let Some(pacer) = &mut pacer {
                    pacer.captured(clock::now());
                }
                let encoded = encoder.encode(&frame, force_keyframe)?;
                force_keyframe = false;
                rows.push(Row {
                    id: encoded.id,
                    times: encoded.times,
                    bytes: encoded.data.len(),
                    keyframe: encoded.keyframe,
                    outcome: Outcome::NotDecoded,
                });
                // Refused only when the viewer has ended, which ends this loop too.
                if !shared.handoff.push(encoded) {
                    break;
                }
            }
        }
    }
    Ok(HostReport {
        gpu: gpu.name.clone(),
        size,
        refresh_hz,
        fps,
        bitrate_mbps: bitrate_mbps(size),
        rows,
        holds,
        resizes,
    })
}

fn run_viewer(shared: &Shared, options: &Options) -> Result<Vec<Shown>> {
    let gpu = Gpu::for_display(options.display)?;
    let layout = Layout::for_display(&gpu, options.fullscreen)?;
    // Declared before the presenter, so it is destroyed after it.
    let window = Window::stream(layout.stream, options.fullscreen)?;
    let mut decoder = Decoder::new(&gpu, options.codec)?;
    let mut presenter = Presenter::new(&gpu, window.handle(), options.present)?;
    let mut shown: Vec<Shown> = Vec::new();
    // The newest decoded frame, until it is presented.
    let mut newest: Option<DecodedFrame> = None;

    loop {
        if window.pump() {
            // The host closes the hand-off once it sees this; until then keep decoding.
            shared.stop();
        }
        // With a frame in hand, only look for a newer one; `ready` below does the waiting.
        let wait = if newest.is_some() {
            Duration::ZERO
        } else {
            PUMP_INTERVAL
        };
        match shared.handoff.take_all(wait) {
            // Later frames need earlier ones, so decode them all, but present only the newest.
            Taken::Items(frames) => {
                for encoded in frames {
                    let decoded = decoder.decode(&encoded)?;
                    if decoded.id != encoded.id {
                        return Err(BenchError::WrongFrame {
                            sent: encoded.id,
                            got: decoded.id,
                        });
                    }
                    shown.push(Shown {
                        id: decoded.id,
                        decoded: decoded.times.decoded,
                        presented: None,
                    });
                    newest = Some(decoded);
                }
            }
            Taken::TimedOut => {}
            Taken::Closed => return Ok(shown),
        }
        if newest.is_none() || !presenter.ready(READY_INTERVAL) {
            continue;
        }
        if let (Some(frame), Some(entry)) = (newest.take(), shown.last_mut()) {
            let Some(mut presented) = presenter.present(&frame)? else {
                continue;
            };
            if options.wait_gpu {
                presented = gpu.wait_idle()?;
            }
            entry.presented = Some(presented);
            // Only the first call has an effect.
            let _ = shared.first_presented.compare_exchange(
                0,
                presented,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
    }
}

/// Spaces captures when the requested rate is below the refresh rate.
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

    fn wait(&self, now: Ns) -> Duration {
        Duration::from_nanos(self.due.saturating_sub(now))
    }

    /// Keeps the average rate, but does not make up for time lost while the screen was still.
    fn captured(&mut self, now: Ns) {
        let next = self.due + self.period;
        self.due = if next < now { now + self.period } else { next };
    }
}

/// Fills in what the viewer recorded.
fn merge(mut rows: Vec<Row>, shown: Vec<Shown>) -> Vec<Row> {
    let shown: HashMap<u64, Shown> = shown.into_iter().map(|s| (s.id, s)).collect();
    for row in &mut rows {
        if let Some(shown) = shown.get(&row.id) {
            row.times = FrameTimes {
                decoded: shown.decoded,
                presented: shown.presented.unwrap_or(0),
                ..row.times
            };
            row.outcome = match shown.presented {
                Some(_) => Outcome::Presented,
                None => Outcome::Superseded,
            };
        }
    }
    rows
}

fn publish(
    options: &Options,
    shared: &Shared,
    host: HostReport,
    shown: Vec<Shown>,
    motion: Option<Drawn>,
    ended: Ns,
) -> Result<()> {
    let first = shared.first_presented.load(Ordering::Relaxed);
    let start = if first == 0 {
        ended
    } else {
        first + seconds(options.warmup)
    };
    let window = stats::Window {
        start,
        end: ended.min(start + seconds(options.seconds)),
    };
    let rows = merge(host.rows, shown);
    let summary = stats::summarize(&rows, window);
    let holds: Vec<Duration> = host
        .holds
        .iter()
        .filter(|(time, _)| window.contains(*time))
        .map(|(_, waited)| *waited)
        .collect();
    let context = Context {
        gpu: host.gpu,
        size: host.size,
        refresh_hz: host.refresh_hz,
        codec: options.codec,
        fps: host.fps,
        bitrate_mbps: host.bitrate_mbps,
        present: options.present,
        wait_gpu: options.wait_gpu,
        fullscreen: options.fullscreen,
        release: !cfg!(debug_assertions),
        motion_fps: motion.map(|m| m.fps()),
    };
    let holds = Holds {
        count: holds.len(),
        longest_ms: holds.iter().max().map_or(0.0, |d| d.as_secs_f64() * 1e3),
    };
    let text = report::render(&context, &summary, &holds, host.resizes, window.seconds());
    println!("{text}");

    if let Some(path) = &options.csv {
        let summary_path = path.with_extension("txt");
        write(path, &report::csv(&rows, window))?;
        write(&summary_path, &text)?;
        println!("  Wrote {} and {}", path.display(), summary_path.display());
    }
    Ok(())
}

/// Finds a mistyped path before the run instead of after it.
fn check_folder(path: &Path) -> Result<()> {
    match path.parent() {
        Some(folder) if folder != Path::new("") && !folder.is_dir() => Err(BenchError::Run(
            format!("the folder {} does not exist", folder.display()),
        )),
        _ => Ok(()),
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).map_err(|source| BenchError::Write {
        path: path.into(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacer_keeps_the_average_rate() {
        let mut pacer = Pacer::new(100);
        let period = 10_000_000;
        let start = 1_000 * period;
        assert_eq!(pacer.wait(start), Duration::ZERO);
        pacer.captured(start);
        assert_eq!(pacer.due, start + period);
        // Captured 3 ms late: the next one is due on the original schedule.
        pacer.captured(start + period + 3_000_000);
        assert_eq!(pacer.due, start + 2 * period);
    }

    #[test]
    fn pacer_does_not_rush_after_a_pause() {
        let mut pacer = Pacer::new(100);
        let period = 10_000_000;
        pacer.captured(period);
        let late = 500 * period;
        pacer.captured(late);
        assert_eq!(pacer.due, late + period);
    }

    #[test]
    fn merge_marks_what_happened_to_each_frame() {
        let row = |id| Row {
            id,
            times: FrameTimes {
                captured: 1,
                ..Default::default()
            },
            bytes: 0,
            keyframe: false,
            outcome: Outcome::NotDecoded,
        };
        let shown = |id, presented| Shown {
            id,
            decoded: 5,
            presented,
        };
        let rows = merge(
            vec![row(1), row(2), row(3)],
            vec![shown(1, None), shown(2, Some(9))],
        );
        let outcomes: Vec<Outcome> = rows.iter().map(|r| r.outcome).collect();
        assert_eq!(
            outcomes,
            [Outcome::Superseded, Outcome::Presented, Outcome::NotDecoded]
        );
        assert_eq!((rows[0].times.decoded, rows[0].times.presented), (5, 0));
        assert_eq!((rows[1].times.captured, rows[1].times.presented), (1, 9));
    }

    #[test]
    fn a_panicking_thread_stops_the_run_and_keeps_its_message() {
        let shared = Arc::new(Shared::new());
        let body: fn(&Shared, &Options) -> Result<()> = |_, _| panic!("boom");
        let thread = start("host", &shared, &Options::default(), body).unwrap();
        assert!(matches!(shared.handoff.take_all(STOP_LIMIT), Taken::Closed));
        assert!(shared.stopping());
        assert!(finish("host", thread).unwrap_err().contains("boom"));
    }
}
