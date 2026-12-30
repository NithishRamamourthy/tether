//! Another device's sound as a microphone of this PC, through a virtual one that comes with
//! Steam: what is played into its output, programs hear from its input.
//!
//! Nothing here changes which devices Windows uses, and nothing is installed.

use crate::Sample;
use crate::device::{Place, SoundThread};
use crate::playback::{self, Problem};

const ADAPTER: &str = "Steam Streaming Microphone";
/// What the user chooses in the other program.
pub const NAME: &str = "Microphone (Steam Streaming Microphone)";
pub const ADVICE: &str = "This PC has no virtual microphone yet. Steam brings one: install Steam, \
                          stream any game once from another device with Steam's Remote Play, and \
                          look here again.";

pub fn is_installed() -> bool {
    let _thread = SoundThread::new();
    Place::Adapter(ADAPTER).open().is_ok()
}

/// Lets programs hear what `fill` writes until `stopping` returns true. It waits for the device
/// if there is none.
pub fn run(
    stopping: impl Fn() -> bool,
    fill: impl FnMut(&mut [Sample]),
    on_problem: impl FnMut(Problem),
) {
    playback::run_on(Place::Adapter(ADAPTER), stopping, fill, on_problem);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{Event, adapter_of, our_format};
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::time::{Duration, Instant};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;

    /// Records from the input that belongs to it, and returns the loudest sample.
    fn hear(length: Duration) -> f32 {
        let _thread = SoundThread::new();
        // SAFETY: COM is ready on this thread, and the buffer holds as much as Windows says.
        unsafe {
            let all: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let devices = all
                .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
                .unwrap();
            let device = (0..devices.GetCount().unwrap())
                .map(|n| devices.Item(n).unwrap())
                .find(|device| adapter_of(device).is_ok_and(|name| name == ADAPTER))
                .expect("the virtual microphone has an input");
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            let shared = AUDCLNT_SHAREMODE_SHARED;
            client
                .Initialize(shared, flags, 0, 0, &our_format(), None)
                .unwrap();
            let event = Event::new().unwrap();
            client.SetEventHandle(event.handle()).unwrap();
            let capture: IAudioCaptureClient = client.GetService().unwrap();
            client.Start().unwrap();
            let (since, mut loudest) = (Instant::now(), 0.0f32);
            while since.elapsed() < length {
                event.wait(100);
                while capture.GetNextPacketSize().unwrap() > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                        .unwrap();
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                        let samples = std::slice::from_raw_parts(
                            data.cast::<f32>().cast_const(),
                            frames as usize * 2,
                        );
                        loudest = samples.iter().fold(loudest, |l, s| l.max(s.abs()));
                    }
                    capture.ReleaseBuffer(frames).unwrap();
                }
            }
            client.Stop().unwrap();
            loudest
        }
    }

    /// Nobody hears it, since nothing of the usual devices is touched.
    #[test]
    #[ignore = "needs Steam's virtual microphone"]
    fn programs_hear_a_tone() {
        assert!(is_installed());
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut at = 0u32;
                let tone = |out: &mut [Sample]| {
                    for sample in out {
                        let time = f64::from(at) / 48_000.0;
                        *sample = [(time * 440.0 * std::f64::consts::TAU).sin() as f32 * 0.5; 2];
                        at = (at + 1) % 48_000;
                    }
                };
                run(|| stop.load(SeqCst), tone, |_| {});
            });
            std::thread::sleep(Duration::from_millis(500));
            let loudest = hear(Duration::from_secs(1));
            stop.store(true, SeqCst);
            println!("loudest: {loudest}");
            assert!(loudest > 0.1);
        });
    }
}
