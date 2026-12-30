//! Records what this machine plays.

use crate::device::{DefaultDevice, Event, SoundThread, our_format};
use crate::meters::Output;
use crate::programs;
use media::clock::{self, Ns};
use media::opus::SLICE_SAMPLES;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::{Error, Result};

pub type Slice = [f32; SLICE_SAMPLES];

const DEVICE_CHECK: Duration = Duration::from_millis(500);
/// Failures in a row that are worth telling someone.
const PROBLEM_AFTER: u32 = 4;
/// A recording that lasted this long worked.
const GOOD_WHILE: Duration = Duration::from_secs(5);
/// In units of 100 ns. Only a reserve: the events come every 10 ms.
const BUFFER: i64 = 1_000_000;
/// The rest of a slice is worthless after a pause this long.
const PAUSE: Duration = Duration::from_millis(50);
/// Checks in a row that found programs playing while the recording was silent. The meters and
/// the recording are never read at the same moment, so one check proves nothing.
const DEAF_AFTER: u32 = 4;
/// Quieter than any sound, but dither can be there without one.
const SILENCE: f32 = 1e-5;
/// Some programs play silence without end. Stop sending it after a second.
const MAX_SILENT_SLICES: u32 = 200;

#[derive(Clone, Debug)]
pub enum Problem {
    /// Programs have nothing to play to. It can still be plugged in.
    NoOutput,
    Failed(Error),
    /// Programs play, but Windows gives us only silence. `mute` tells whether the device is.
    Silent {
        mute: bool,
    },
}

/// Records what an output plays, instead of what an input hears.
const PLAYED: u32 = AUDCLNT_STREAMFLAGS_LOOPBACK;

/// Why a recording ended without an error.
#[derive(PartialEq)]
pub(crate) enum End {
    Stopped,
    DeviceChanged,
    /// Programs play, but the recording is silent.
    Deaf,
}

/// Calls `on_slice` for every 5 ms of sound until `stopping` returns true. While nothing plays,
/// there are no calls. `on_problem` hears why there cannot be any.
pub fn run(
    stopping: impl Fn() -> bool,
    mut on_slice: impl FnMut(&Slice, Ns),
    mut on_problem: impl FnMut(Problem),
) {
    let _thread = SoundThread::new();
    let mut failures = 0u32;
    if DefaultDevice::open(eRender).is_err_and(|e| e.code() == ERROR_NOT_FOUND.to_hresult()) {
        on_problem(Problem::NoOutput);
    }
    // Some machines record programs without an error, and yet without any sound.
    let mut programs_work = true;
    let mut told = false;
    while !stopping() {
        let started = Instant::now();
        let mut result = Err(Error::empty());
        if programs_work {
            result = programs::open().and_then(|client| {
                record(&client, PLAYED, None, &stopping, &mut on_slice, || true)
            });
            if matches!(result, Ok(End::Deaf)) {
                programs_work = false;
            }
        }
        // An error means that the device is gone, or that there is none.
        if !matches!(result, Ok(End::Stopped)) {
            result = DefaultDevice::open(eRender).and_then(|device| {
                // SAFETY: a live object.
                let client = unsafe { device.device.Activate(CLSCTX_ALL, None) }?;
                // There is nothing left to try, so it goes on.
                let deaf = || {
                    if !told {
                        told = true;
                        let mute = Output::read().is_ok_and(|output| output.is_mute());
                        on_problem(Problem::Silent { mute });
                    }
                    false
                };
                record(
                    &client,
                    PLAYED,
                    Some(&device),
                    &stopping,
                    &mut on_slice,
                    deaf,
                )
            });
        }
        if started.elapsed() > GOOD_WHILE {
            failures = 0;
        }
        if let Err(error) = result {
            failures += 1;
            // A device that is being replaced fails for a moment.
            if failures == PROBLEM_AFTER {
                on_problem(Problem::Failed(error));
            }
            std::thread::sleep(DEVICE_CHECK);
        }
    }
}

/// Returns when the device, if there is one, is no longer the usual one, or when the recording
/// is silent although programs play and `give_up` agrees.
pub(crate) fn record(
    client: &IAudioClient,
    source: u32,
    device: Option<&DefaultDevice>,
    stopping: &impl Fn() -> bool,
    on_slice: &mut impl FnMut(&Slice, Ns),
    mut give_up: impl FnMut() -> bool,
) -> Result<End> {
    let event = Event::new()?;
    // SAFETY: a live client, a valid format, and an event that outlives the recording.
    let capture = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            source
                | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            BUFFER,
            0,
            &our_format(),
            None,
        )?;
        client.SetEventHandle(event.handle())?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        capture
    };
    let mut slicer = Slicer::default();
    let mut checked = Instant::now();
    let mut deaf = 0;
    let mut end = End::Stopped;
    while !stopping() {
        event.wait(20);
        // SAFETY: a live client whose format is ours, so the buffer holds `frames` pairs of
        // floats until it is released.
        unsafe {
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let len = frames as usize * 2;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    slicer.add(std::iter::repeat_n(0.0, len), on_slice);
                } else {
                    let samples = std::slice::from_raw_parts(data.cast::<f32>(), len);
                    slicer.add(samples.iter().copied(), on_slice);
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
        if checked.elapsed() >= DEVICE_CHECK {
            checked = Instant::now();
            if device.is_some_and(DefaultDevice::has_changed) {
                end = End::DeviceChanged;
                break;
            }
            let heard = std::mem::take(&mut slicer.heard);
            let missing =
                !heard && Output::read().is_ok_and(|output| output.others_play(std::process::id()));
            deaf = if missing { deaf + 1 } else { 0 };
            if deaf >= DEAF_AFTER {
                deaf = 0;
                if give_up() {
                    end = End::Deaf;
                    break;
                }
            }
        }
    }
    // SAFETY: a live client.
    unsafe { client.Stop() }?;
    Ok(end)
}

/// The loudest sample that a recording gets within `time`.
pub(crate) fn loudest(client: &IAudioClient, time: Duration) -> Result<f32> {
    let end = Instant::now() + time;
    let mut peak = 0.0f32;
    let mut on_slice = |slice: &Slice, _: Ns| {
        peak = slice.iter().fold(peak, |a, b| a.max(b.abs()));
    };
    let stopping = || Instant::now() >= end;
    record(client, PLAYED, None, &stopping, &mut on_slice, || false)?;
    Ok(peak)
}

/// Cuts sound into slices.
#[derive(Default)]
struct Slicer {
    rest: Vec<f32>,
    added: Option<Instant>,
    silent: u32,
    /// Whether there was any sound since somebody last looked.
    heard: bool,
}

impl Slicer {
    fn add(&mut self, samples: impl Iterator<Item = f32>, on_slice: &mut impl FnMut(&Slice, Ns)) {
        let now = Instant::now();
        if self.added.replace(now).is_some_and(|at| now - at > PAUSE) {
            self.rest.clear();
        }
        self.rest.extend(samples);
        let (slices, rest) = self.rest.as_chunks::<SLICE_SAMPLES>();
        for slice in slices {
            self.silent = if slice.iter().all(|&s| s == 0.0) {
                self.silent.saturating_add(1)
            } else {
                0
            };
            self.heard |= slice.iter().any(|s| s.abs() > SILENCE);
            if self.silent <= MAX_SILENT_SLICES {
                on_slice(slice, clock::now());
            }
        }
        self.rest = rest.to_vec();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_are_whole_and_long_silence_is_left_out() {
        let mut slicer = Slicer::default();
        let mut count = 0;
        let mut seen: Vec<f32> = Vec::new();
        for n in 0..10 {
            let samples = (0..700).map(|i| (n * 700 + i) as f32 + 1.0);
            slicer.add(samples, &mut |slice, _| seen.extend(slice));
        }
        let expected: Vec<f32> = (0..14 * SLICE_SAMPLES).map(|i| i as f32 + 1.0).collect();
        assert_eq!(seen, expected);
        for _ in 0..500 {
            slicer.add(std::iter::repeat_n(0.0, SLICE_SAMPLES), &mut |_, _| {
                count += 1
            });
        }
        assert!((200..=202).contains(&count), "{count}");
        slicer.add(std::iter::repeat_n(0.1, SLICE_SAMPLES * 2), &mut |_, _| {
            count += 100
        });
        assert!(count > 300);
    }
}
