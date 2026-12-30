//! Plays sound with as little buffering as the device allows.

use crate::Sample;
use crate::device::{Event, Place, SoundThread, our_format};
use crate::meters::Output as Mixer;
use media::opus::SAMPLE_RATE;
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::core::{Error, GUID, Result};

const DEVICE_CHECK: Duration = Duration::from_millis(500);
/// Failures in a row that are worth telling someone.
const PROBLEM_AFTER: u32 = 4;
/// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.
const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

pub enum Problem {
    /// The device, or this program in Windows' volume mixer, is muted or at zero.
    Mute,
    Failed(Error),
}

/// Plays what `fill` writes until `stopping` returns true, and follows changes of the output
/// device. `on_problem` hears why nobody can hear it.
pub fn run(
    stopping: impl Fn() -> bool,
    fill: impl FnMut(&mut [Sample]),
    on_problem: impl FnMut(Problem),
) {
    run_on(Place::Usual, stopping, fill, on_problem);
}

pub(crate) fn run_on(
    place: Place,
    stopping: impl Fn() -> bool,
    mut fill: impl FnMut(&mut [Sample]),
    mut on_problem: impl FnMut(Problem),
) {
    let _thread = SoundThread::new();
    let mut failures = 0u32;
    let mut told = false;
    while !stopping() {
        let on_start = || {
            failures = 0;
            if !told && place == Place::Usual && is_mute() {
                told = true;
                on_problem(Problem::Mute);
            }
        };
        // An error means that the device is gone, or that there is none.
        if let Err(error) = play(place, &stopping, &mut fill, on_start) {
            failures += 1;
            if failures == PROBLEM_AFTER {
                on_problem(Problem::Failed(error));
            }
            std::thread::sleep(DEVICE_CHECK);
        }
    }
}

fn is_mute() -> bool {
    Mixer::read().is_ok_and(|mixer| {
        let own = std::process::id();
        let silenced = |p: &crate::meters::Program| p.muted || p.volume == 0.0;
        mixer.is_mute()
            || mixer
                .programs
                .iter()
                .any(|p| p.process == own && silenced(p))
    })
}

struct Output {
    client: IAudioClient,
    channels: usize,
    /// How much Windows takes at a time.
    period: u32,
}

/// Returns when the device has changed.
fn play(
    place: Place,
    stopping: &impl Fn() -> bool,
    fill: &mut impl FnMut(&mut [Sample]),
    on_start: impl FnOnce(),
) -> Result<()> {
    let mut on_start = Some(on_start);
    let device = place.open()?;
    let event = Event::new()?;
    // The quickest way does not convert the format, so not every device can use it.
    let output = open_quickest(device.device())
        .and_then(|output| output.map_or_else(|| open_converting(device.device()), Ok))?;
    let client = &output.client;
    // SAFETY: a live client that was just initialised, and an event that outlives it.
    let (render, size): (IAudioRenderClient, u32) = unsafe {
        client.SetEventHandle(event.handle())?;
        (client.GetService()?, client.GetBufferSize()?)
    };
    // One part plays while the next one waits.
    let queue = (output.period * 2).min(size);
    let mut samples = vec![[0.0; 2]; size as usize];
    let mut started = false;
    let mut checked = Instant::now();
    while !stopping() {
        // SAFETY: a live client. The buffer has room for `frames` moments with `channels`
        // floats each, until it is released.
        unsafe {
            let frames = queue.saturating_sub(client.GetCurrentPadding()?);
            if frames > 0 {
                let samples = &mut samples[..frames as usize];
                fill(samples);
                let data = render.GetBuffer(frames)?.cast::<f32>();
                let len = frames as usize * output.channels;
                spread(samples, std::slice::from_raw_parts_mut(data, len));
                render.ReleaseBuffer(frames, 0)?;
            }
            if !started {
                client.Start()?;
                started = true;
            }
        }
        if let Some(on_start) = on_start.take() {
            on_start();
        }
        event.wait(20);
        if checked.elapsed() >= DEVICE_CHECK {
            checked = Instant::now();
            if device.has_changed() {
                break;
            }
        }
    }
    // SAFETY: a live client.
    unsafe { client.Stop() }
}

/// Copies stereo to the first two of any number of channels.
fn spread(samples: &[Sample], out: &mut [f32]) {
    let channels = out.len() / samples.len().max(1);
    for (sample, out) in samples.iter().zip(out.chunks_exact_mut(channels.max(1))) {
        match out {
            [mono] => *mono = (sample[0] + sample[1]) / 2.0,
            [left, right, others @ ..] => {
                [*left, *right] = *sample;
                others.fill(0.0);
            }
            [] => {}
        }
    }
}

/// Uses the device's shortest period. Returns `None` if its format does not suit us.
fn open_quickest(device: &IMMDevice) -> Result<Option<Output>> {
    // SAFETY: live objects and valid locals. Windows allocates the format, which is longer than
    // its base if the tag says so, and it is freed on every path.
    unsafe {
        let Ok(client) = device.Activate::<IAudioClient3>(CLSCTX_ALL, None) else {
            return Ok(None);
        };
        let format = client.GetMixFormat()?;
        let base = std::ptr::read_unaligned(format);
        let is_float = match u32::from(base.wFormatTag) {
            3 => true,
            0xFFFE if base.cbSize >= 22 => {
                let long = std::ptr::read_unaligned(format.cast::<WAVEFORMATEXTENSIBLE>());
                std::ptr::read_unaligned(&raw const long.SubFormat) == FLOAT
            }
            _ => false,
        };
        let suits = is_float
            && base.wBitsPerSample == 32
            && base.nSamplesPerSec == SAMPLE_RATE
            && base.nChannels > 0;
        let result = if suits {
            let (mut default, mut step, mut shortest, mut longest) = (0, 0, 0, 0);
            client
                .GetSharedModeEnginePeriod(
                    format,
                    &mut default,
                    &mut step,
                    &mut shortest,
                    &mut longest,
                )
                .and_then(|()| {
                    client.InitializeSharedAudioStream(
                        AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                        shortest,
                        format,
                        None,
                    )
                })
                .map(|()| Output {
                    client: client.into(),
                    channels: base.nChannels.into(),
                    period: shortest,
                })
                .ok()
        } else {
            None
        };
        CoTaskMemFree(Some(format.cast_const().cast()));
        Ok(result)
    }
}

fn open_converting(device: &IMMDevice) -> Result<Output> {
    // SAFETY: a live object, a valid format and a valid local.
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            0,
            0,
            &our_format(),
            None,
        )?;
        let mut period = 0;
        client.GetDevicePeriod(Some(&mut period), None)?;
        Ok(Output {
            client,
            channels: 2,
            period: (period * i64::from(SAMPLE_RATE) / 10_000_000) as u32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_fits_any_number_of_channels() {
        let samples = [[0.2, 0.4], [0.6, 0.8]];
        let mut mono = [9.0; 2];
        spread(&samples, &mut mono);
        assert!((mono[0] - 0.3).abs() < 1e-6 && (mono[1] - 0.7).abs() < 1e-6);
        let mut four = [9.0; 8];
        spread(&samples, &mut four);
        assert_eq!(four, [0.2, 0.4, 0.0, 0.0, 0.6, 0.8, 0.0, 0.0]);
    }
}
