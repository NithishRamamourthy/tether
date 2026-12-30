//! Records the microphone that Windows currently prefers.

use crate::capture::{End, Slice, record};
use crate::device::{DefaultDevice, SoundThread};
use media::clock::Ns;
use std::time::Duration;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::{Error, Interface, Result};

const RETRY: Duration = Duration::from_millis(500);
/// Failures in a row that are worth telling someone.
const PROBLEM_AFTER: u32 = 4;

/// Calls `on_slice` for every 5 ms until `stopping` returns true, but not during long silence.
/// `on_problem` hears once why there is nothing to record.
pub fn run(
    stopping: impl Fn() -> bool,
    mut on_slice: impl FnMut(&Slice, Ns),
    on_problem: impl FnOnce(Error),
) {
    let _thread = SoundThread::new();
    let mut on_problem = Some(on_problem);
    let mut failures = 0;
    while !stopping() {
        match once(&stopping, &mut on_slice) {
            Ok(_) => failures = 0,
            Err(error) => {
                failures += 1;
                if failures == PROBLEM_AFTER
                    && let Some(on_problem) = on_problem.take()
                {
                    on_problem(error);
                }
                std::thread::sleep(RETRY);
            }
        }
    }
}

fn once(stopping: &impl Fn() -> bool, on_slice: &mut impl FnMut(&Slice, Ns)) -> Result<End> {
    let device = DefaultDevice::open(eCapture)?;
    // SAFETY: a live object, and a structure that states its size.
    let client: IAudioClient = unsafe {
        let client: IAudioClient2 = device.device.Activate(CLSCTX_ALL, None)?;
        // Windows then keeps what the speakers play out of it, if the device can do that.
        let _ = client.SetClientProperties(&AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            eCategory: AudioCategory_Communications,
            ..Default::default()
        });
        client.cast()?
    };
    record(&client, 0, Some(&device), stopping, on_slice, || false)
}
