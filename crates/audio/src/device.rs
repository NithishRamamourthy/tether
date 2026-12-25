//! What capture and playback share.

use media::opus::{CHANNELS, SAMPLE_RATE};
use std::marker::PhantomData;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, Result, w};

/// Prepares the current thread for work with sound devices.
pub struct SoundThread {
    priority: Option<HANDLE>,
    com: bool,
    /// Both settings belong to this thread.
    _not_send: PhantomData<*const ()>,
}

impl SoundThread {
    pub fn new() -> Self {
        let mut task = 0;
        // SAFETY: plain calls with a valid local, undone in `drop` on the same thread.
        unsafe {
            Self {
                com: CoInitializeEx(None, COINIT_MULTITHREADED).is_ok(),
                // Without the priority it works too, only less reliably.
                priority: AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task).ok(),
                _not_send: PhantomData,
            }
        }
    }
}

impl Drop for SoundThread {
    fn drop(&mut self) {
        // SAFETY: undoes what `new` did.
        unsafe {
            if let Some(handle) = self.priority {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
            if self.com {
                CoUninitialize();
            }
        }
    }
}

/// The output device that Windows currently prefers.
pub struct DefaultDevice {
    enumerator: IMMDeviceEnumerator,
    pub device: IMMDevice,
    id: Vec<u16>,
}

impl DefaultDevice {
    pub fn open() -> Result<Self> {
        // SAFETY: COM is ready on this thread.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        let (device, id) = current(&enumerator)?;
        Ok(Self {
            enumerator,
            device,
            id,
        })
    }

    /// Whether the user or Windows has switched to another device.
    pub fn has_changed(&self) -> bool {
        !current(&self.enumerator).is_ok_and(|(_, id)| id == self.id)
    }
}

fn current(enumerator: &IMMDeviceEnumerator) -> Result<(IMMDevice, Vec<u16>)> {
    // SAFETY: a live object.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }?;
    let id = id_of(&device)?;
    Ok((device, id))
}

pub fn id_of(device: &IMMDevice) -> Result<Vec<u16>> {
    // SAFETY: a live object. The caller frees the returned, NUL-terminated string.
    unsafe {
        let raw = device.GetId()?;
        let id = PCWSTR(raw.0).as_wide().to_vec();
        CoTaskMemFree(Some(raw.0.cast_const().cast()));
        Ok(id)
    }
}

/// Stereo with 32-bit floats at the rate that Opus uses.
pub fn our_format() -> WAVEFORMATEX {
    let block = CHANNELS as u16 * 4;
    WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: CHANNELS as u16,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// Set by Windows whenever a device wants attention.
pub struct Event(HANDLE);

impl Event {
    pub fn new() -> Result<Self> {
        // SAFETY: a plain call. We own the handle.
        unsafe { CreateEventW(None, false, false, None) }.map(Self)
    }

    pub fn handle(&self) -> HANDLE {
        self.0
    }

    /// Returns false after `millis` without a signal.
    pub fn wait(&self, millis: u32) -> bool {
        // SAFETY: our own handle.
        unsafe { WaitForSingleObject(self.0, millis) == WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
