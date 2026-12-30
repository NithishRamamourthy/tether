//! Steam's virtual speaker, "Steam Streaming Speakers".
//!
//! Programs play only if there is an output device, and a machine without a speaker may have
//! none. This one is a device like any other, and what it plays can be recorded. The driver
//! belongs to Valve, so it is installed from the copy that comes with Steam.

use crate::device::{SoundThread, id_of};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::{E_FAIL, ERROR_FILE_NOT_FOUND, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFilesCommonX86, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{Error, GUID, HRESULT, HSTRING, IUnknown, PCWSTR, Result};
use windows::core::{interface, w};

const NAME: &str = "Steam Streaming Speakers";
/// Steam's virtual microphone has an output as well, which nobody hears either.
const STEAM: &str = "Steam Streaming";
const HARDWARE_ID: &str = r"ROOT\SteamStreamingSpeakers";
const INF: &str = r"Steam\drivers\Windows10\x64\SteamStreamingSpeakers.inf";
const APPEARS: Duration = Duration::from_secs(20);
/// PKEY_DeviceInterface_FriendlyName: the name of the adapter, which people cannot change.
const ADAPTER: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822),
    pid: 2,
};
/// Windows keeps a usual device for each.
const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

/// The usual devices, one per role. Empty where there is none.
pub type Usual = [String; 3];

/// What the sound settings of Windows use. It is not documented, but has been the same since
/// Windows 7. Only the one call is used; the others keep its place.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    unsafe fn get_mix_format(&self) -> HRESULT;
    unsafe fn get_device_format(&self) -> HRESULT;
    unsafe fn reset_device_format(&self) -> HRESULT;
    unsafe fn set_device_format(&self) -> HRESULT;
    unsafe fn get_processing_period(&self) -> HRESULT;
    unsafe fn set_processing_period(&self) -> HRESULT;
    unsafe fn get_share_mode(&self) -> HRESULT;
    unsafe fn set_share_mode(&self) -> HRESULT;
    unsafe fn get_property(&self) -> HRESULT;
    unsafe fn set_property(&self) -> HRESULT;
    unsafe fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

struct Output {
    id: String,
    adapter: String,
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM is ready, because every way in here makes a `SoundThread`.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// The output devices that work now.
fn outputs() -> Result<Vec<Output>> {
    // SAFETY: live objects.
    unsafe {
        let devices = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let read = |n| -> Result<Output> {
            let device = devices.Item(n)?;
            let adapter = device.OpenPropertyStore(STGM_READ)?.GetValue(&ADAPTER)?;
            Ok(Output {
                id: String::from_utf16_lossy(&id_of(&device)?),
                adapter: adapter.to_string(),
            })
        };
        Ok((0..devices.GetCount()?)
            .filter_map(|n| read(n).ok())
            .collect())
    }
}

fn usual() -> Result<Usual> {
    let enumerator = enumerator()?;
    Ok(ROLES.map(|role| {
        // SAFETY: a live object.
        unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) }
            .and_then(|device| id_of(&device))
            .map(|id| String::from_utf16_lossy(&id))
            .unwrap_or_default()
    }))
}

fn make_usual(id: &str, role: ERole) -> Result<()> {
    // SAFETY: the interface as Windows has it, and a string that outlives the call.
    unsafe {
        let config: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        config
            .set_default_endpoint(PCWSTR(HSTRING::from(id).as_ptr()), role)
            .ok()
    }
}

fn find(outputs: &[Output]) -> Option<&Output> {
    outputs.iter().find(|output| output.adapter == NAME)
}

/// The devices that should be the usual ones without us. After a crash or a power cut the
/// virtual one may still be, and then another has to do.
fn original(usual: Usual, outputs: &[Output]) -> Usual {
    usual.map(|id| {
        let real = |output: &&Output| !output.adapter.starts_with(STEAM);
        if find(outputs).is_none_or(|speaker| speaker.id != id) {
            return id;
        }
        let other = outputs.iter().find(real);
        other.map(|output| output.id.clone()).unwrap_or_default()
    })
}

pub fn is_installed() -> bool {
    let _thread = SoundThread::new();
    outputs().is_ok_and(|outputs| find(&outputs).is_some())
}

/// Whether programs have anything to play to.
pub fn has_output() -> bool {
    let _thread = SoundThread::new();
    usual().is_ok_and(|usual| !usual[0].is_empty())
}

/// The devices to give to `restore` later. Call it before `switch`.
pub fn note() -> Result<Usual> {
    let _thread = SoundThread::new();
    Ok(original(usual()?, &outputs()?))
}

/// Whether programs play to the virtual speaker, where nobody hears them.
pub fn is_usual() -> Result<bool> {
    let _thread = SoundThread::new();
    let outputs = outputs()?;
    Ok(
        find(&outputs)
            .is_some_and(|speaker| usual().is_ok_and(|usual| usual.contains(&speaker.id))),
    )
}

/// Lets programs play to the virtual speaker, at full volume.
pub fn switch() -> Result<()> {
    let _thread = SoundThread::new();
    let outputs = outputs()?;
    let speaker = find(&outputs).ok_or_else(|| Error::from(ERROR_FILE_NOT_FOUND))?;
    // SAFETY: live objects, a string that outlives the call, and no event context.
    unsafe {
        let device = enumerator()?.GetDevice(&HSTRING::from(&speaker.id))?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        // Its recording is as quiet as the device.
        volume.SetMasterVolumeLevelScalar(1.0, std::ptr::null())?;
        volume.SetMute(false, std::ptr::null())?;
    }
    for role in ROLES {
        make_usual(&speaker.id, role)?;
    }
    Ok(())
}

/// Brings the usual devices back, except where a person has chosen another one meanwhile.
pub fn restore(original: &Usual) -> Result<()> {
    let _thread = SoundThread::new();
    let outputs = outputs()?;
    let Some(speaker) = find(&outputs) else {
        return Ok(());
    };
    let now = usual()?;
    let mut result = Ok(());
    for ((role, now), before) in ROLES.into_iter().zip(now).zip(original) {
        // One that is unplugged now would be refused. Windows has its own next choice then.
        if now == speaker.id && outputs.iter().any(|output| output.id == *before) {
            result = result.and(make_usual(before, role));
        }
    }
    result
}

/// Steam's copy of the driver, if Steam is here.
pub fn driver() -> Option<PathBuf> {
    // Asks Windows, because users can change the environment that elevated programs get.
    // SAFETY: a static id. Windows allocates the string, which is freed once.
    let common = unsafe {
        let raw =
            SHGetKnownFolderPath(&FOLDERID_ProgramFilesCommonX86, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast_const().cast()));
        path.ok()?
    };
    Some(PathBuf::from(common).join(INF)).filter(|path| path.is_file())
}

/// Installs the driver, and keeps the usual devices. Needs administrator rights.
pub fn install() -> Result<()> {
    if is_installed() {
        return Ok(());
    }
    let inf = driver().ok_or_else(|| Error::from(ERROR_FILE_NOT_FOUND))?;
    let before = note()?;
    create_device()?;
    // SAFETY: strings that outlive the call. Windows checks the driver's signature.
    unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            None,
            &HSTRING::from(HARDWARE_ID),
            &HSTRING::from(inf.as_path()),
            INSTALLFLAG_FORCE,
            None,
        )
    }?;
    let start = Instant::now();
    while !is_installed() {
        if start.elapsed() > APPEARS {
            return Err(Error::from_hresult(E_FAIL));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    // Windows may prefer a new device, but only a little later.
    std::thread::sleep(Duration::from_secs(1));
    restore(&before)
}

/// Registers the device that the driver is for, unless an earlier attempt did.
fn create_device() -> Result<()> {
    // A list of strings, which ends with an empty one.
    let id: Vec<u8> = format!("{HARDWARE_ID}\0\0")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let empty = || SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    };
    // SAFETY: the lists are live until they are closed once, and structures state their sizes.
    unsafe {
        if let Ok(known) = SetupDiGetClassDevsW(
            None,
            w!(r"ROOT\STEAMSTREAMINGSPEAKERS"),
            None,
            DIGCF_ALLCLASSES,
        ) {
            let exists = SetupDiEnumDeviceInfo(known, 0, &mut empty()).is_ok();
            let _ = SetupDiDestroyDeviceInfoList(known);
            if exists {
                return Ok(());
            }
        }
        let list = SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None)?;
        let mut device = empty();
        let result = SetupDiCreateDeviceInfoW(
            list,
            w!("SteamStreamingSpeakers"),
            &GUID_DEVCLASS_MEDIA,
            w!("Steam Streaming Speakers"),
            None,
            DICD_GENERATE_ID,
            Some(&mut device),
        )
        .and_then(|()| {
            SetupDiSetDeviceRegistryPropertyW(list, &mut device, SPDRP_HARDWAREID, Some(&id))
        })
        .and_then(|()| SetupDiCallClassInstaller(DIF_REGISTERDEVICE, list, Some(&device)));
        let _ = SetupDiDestroyDeviceInfoList(list);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_virtual_speaker_never_counts_as_the_original() {
        let output = |id: &str, adapter: &str| Output {
            id: id.into(),
            adapter: adapter.into(),
        };
        let all = [
            output("mic", "Steam Streaming Microphone"),
            output("virtual", NAME),
            output("real", "Realtek(R) Audio"),
        ];
        let usual = || ["virtual".into(), "headset".into(), String::new()];
        assert_eq!(original(usual(), &all), ["real", "headset", ""]);
        assert_eq!(original(usual(), &all[..2]), ["", "headset", ""]);
    }
}
