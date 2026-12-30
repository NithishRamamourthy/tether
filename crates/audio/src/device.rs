//! What capture and playback share.

use media::opus::{CHANNELS, SAMPLE_RATE};
use std::marker::PhantomData;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOT_FOUND, HANDLE, PROPERTYKEY, WAIT_OBJECT_0,
};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::core::{GUID, PCWSTR, Result, w};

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

/// The output or input device that Windows currently prefers.
pub struct DefaultDevice {
    enumerator: IMMDeviceEnumerator,
    pub device: IMMDevice,
    id: Vec<u16>,
    /// `eRender` or `eCapture`.
    way: EDataFlow,
}

impl DefaultDevice {
    pub fn open(way: EDataFlow) -> Result<Self> {
        // SAFETY: COM is ready on this thread.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        let (device, id) = current(&enumerator, way)?;
        Ok(Self {
            enumerator,
            device,
            id,
            way,
        })
    }

    /// Whether the user or Windows has switched to another device.
    pub fn has_changed(&self) -> bool {
        !current(&self.enumerator, self.way).is_ok_and(|(_, id)| id == self.id)
    }
}

fn current(enumerator: &IMMDeviceEnumerator, way: EDataFlow) -> Result<(IMMDevice, Vec<u16>)> {
    // SAFETY: a live object.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(way, eConsole) }?;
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

/// PKEY_DeviceInterface_FriendlyName: the name of the adapter, which people cannot change.
const ADAPTER: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822),
    pid: 2,
};

pub fn adapter_of(device: &IMMDevice) -> Result<String> {
    // SAFETY: a live object.
    let name = unsafe { device.OpenPropertyStore(STGM_READ)?.GetValue(&ADAPTER) }?;
    Ok(name.to_string())
}

/// Where sound goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Wherever Windows plays everything else.
    Usual,
    /// The output of the adapter with this name, whether anything else uses it or not.
    Adapter(&'static str),
}

pub enum Opened {
    Usual(DefaultDevice),
    Named(IMMDevice),
}

impl Place {
    pub fn open(self) -> Result<Opened> {
        let Self::Adapter(name) = self else {
            return DefaultDevice::open(eRender).map(Opened::Usual);
        };
        // SAFETY: COM is ready on this thread, and the objects are live.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for n in 0..devices.GetCount()? {
                let device = devices.Item(n)?;
                if adapter_of(&device).is_ok_and(|adapter| adapter == name) {
                    return Ok(Opened::Named(device));
                }
            }
        }
        Err(ERROR_NOT_FOUND.into())
    }
}

impl Opened {
    pub fn device(&self) -> &IMMDevice {
        match self {
            Self::Usual(usual) => &usual.device,
            Self::Named(device) => device,
        }
    }

    pub fn has_changed(&self) -> bool {
        match self {
            Self::Usual(usual) => usual.has_changed(),
            Self::Named(device) => {
                // SAFETY: a live object.
                let state = unsafe { device.GetState() };
                !state.is_ok_and(|state| state == DEVICE_STATE_ACTIVE)
            }
        }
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
