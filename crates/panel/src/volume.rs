//! The volume mixer of Windows: the usual output, the programs on it, and the microphone.
//!
//! The usual devices can change at any time, so they are looked up each time. That is cheap.

use crate::message::{Action, VolumeAction};
use crate::source::Source;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result, w};

const REFUSED: &str = "Windows did not allow this";
const NO_OUTPUT: &str = "This PC has no sound output now";
const NO_MICROPHONE: &str = "This PC has no microphone now";
const NO_PROGRAM: &str = "This program does not play any more";

#[derive(Default)]
pub(crate) struct Volume {
    /// Loading what is behind it takes longer than everything else here.
    devices: Option<IMMDeviceEnumerator>,
    /// By the path of the program. Reading a name opens the file, which need not happen twice a
    /// second.
    names: BTreeMap<String, String>,
}

impl Volume {
    pub fn new() -> Self {
        Self::default()
    }

    fn devices(&mut self) -> Result<IMMDeviceEnumerator> {
        if let Some(devices) = &self.devices {
            return Ok(devices.clone());
        }
        // SAFETY: COM is ready on this thread.
        let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        Ok(self.devices.insert(devices).clone())
    }

    fn output(&mut self) -> Result<IMMDevice> {
        // SAFETY: a live object.
        unsafe { self.devices()?.GetDefaultAudioEndpoint(eRender, eConsole) }
    }

    fn microphones(&mut self) -> Vec<IMMDevice> {
        self.devices().map(|d| microphones(&d)).unwrap_or_default()
    }

    fn programs(&mut self, output: Result<&IMMDevice>) -> Vec<Program> {
        let sessions = output.and_then(sessions);
        let programs = group(sessions.unwrap_or_default());
        self.names.retain(|path, _| programs.contains_key(path));
        let mut programs: Vec<_> = programs
            .into_iter()
            .map(|(path, sessions)| {
                let id = short_id(&path);
                // The key is in small letters, which would show in some names.
                let shown = sessions.first().map_or(path.as_str(), |s| s.path.as_str());
                let shown = shown.to_string();
                let name = self.names.entry(path).or_insert_with(|| name_of(&shown));
                let name = name.clone();
                Program { id, name, sessions }
            })
            .collect();
        programs.sort_by_cached_key(|program| (program.name.to_lowercase(), program.id.clone()));
        programs
    }

    fn change(
        &mut self,
        id: &str,
        change: impl Fn(&ISimpleAudioVolume) -> Result<()>,
    ) -> std::result::Result<(), String> {
        let output = self.output().map_err(|_| NO_OUTPUT)?;
        let programs = self.programs(Ok(&output));
        let program = programs.iter().find(|program| program.id == id);
        // All of its sounds, also if one of them has just ended.
        let done = program
            .ok_or(NO_PROGRAM)?
            .sessions
            .iter()
            .filter(|session| change(&session.control).is_ok())
            .count();
        if done == 0 {
            return Err(REFUSED.into());
        }
        Ok(())
    }
}

impl Source for Volume {
    fn read(&mut self) -> Value {
        let device = self.output();
        let output = device.as_ref().ok().and_then(|device| state(device).ok());
        let apps: Vec<_> = self
            .programs(device.as_ref().map_err(Clone::clone))
            .iter()
            .map(|program| {
                let (level, muted) = program.state();
                json!({
                    "id": program.id,
                    "name": program.name,
                    "percent": percent(level),
                    "muted": muted,
                })
            })
            .collect();
        // Only if all are silent can nobody hear the user.
        let microphone = self
            .microphones()
            .iter()
            .filter_map(|device| state(device).ok())
            .map(|(_, muted)| muted)
            .reduce(|one, other| one && other);
        json!({
            "output": output
                .map(|(level, muted)| json!({ "percent": percent(level), "muted": muted })),
            "apps": apps,
            "microphone": microphone.map(|muted| json!({ "muted": muted })),
        })
    }

    fn act(&mut self, action: Action) -> std::result::Result<(), String> {
        let Action::Volume(action) = action else {
            return Err("This cannot be done here".into());
        };
        // We have no name for ourselves, so everyone who listens is told, as usual.
        const NOBODY: *const windows::core::GUID = std::ptr::null();
        match action {
            VolumeAction::Output { percent } => {
                let device = self.output().map_err(|_| NO_OUTPUT)?;
                // SAFETY: a live object, and the level is within 0 to 1.
                endpoint(&device)
                    .and_then(|volume| unsafe {
                        volume.SetMasterVolumeLevelScalar(level(percent), NOBODY)
                    })
                    .map_err(|_| REFUSED.into())
            }
            VolumeAction::MuteOutput(on) => {
                let device = self.output().map_err(|_| NO_OUTPUT)?;
                mute(&device, on).map_err(|_| REFUSED.into())
            }
            VolumeAction::App { id, percent } => self.change(&id, |volume| {
                // SAFETY: a live object, and the level is within 0 to 1.
                unsafe { volume.SetMasterVolume(level(percent), NOBODY) }
            }),
            VolumeAction::MuteApp { id, on } => self.change(&id, |volume| {
                // SAFETY: a live object.
                unsafe { volume.SetMute(on, NOBODY) }
            }),
            VolumeAction::MuteMicrophone(on) => {
                let microphones = self.microphones();
                if microphones.is_empty() {
                    return Err(NO_MICROPHONE.into());
                }
                // The user must learn it if even one of them stays on.
                let results: Vec<_> = microphones.iter().map(|device| mute(device, on)).collect();
                if results.iter().any(|result| result.is_err()) {
                    return Err(REFUSED.into());
                }
                Ok(())
            }
        }
    }
}

fn percent(level: f32) -> u8 {
    (level.clamp(0.0, 1.0) * 100.0).round() as u8
}

fn level(percent: u8) -> f32 {
    f32::from(percent.min(100)) / 100.0
}

/// A stable name for something that the phone has no business to know, such as a path.
pub(crate) fn short_id(of: impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Windows can prefer another one for calls than for everything else. Then both count.
fn microphones(devices: &IMMDeviceEnumerator) -> Vec<IMMDevice> {
    let mut found = BTreeMap::new();
    for role in [eConsole, eCommunications] {
        // SAFETY: live objects.
        let device = unsafe {
            devices
                .GetDefaultAudioEndpoint(eCapture, role)
                .and_then(|device| Ok((taken(device.GetId()?), device)))
        };
        found.extend(device);
    }
    found.into_values().collect()
}

fn endpoint(device: &IMMDevice) -> Result<IAudioEndpointVolume> {
    // SAFETY: a live object.
    unsafe { device.Activate(CLSCTX_ALL, None) }
}

/// The level from 0 to 1, and whether it is muted.
fn state(device: &IMMDevice) -> Result<(f32, bool)> {
    let volume = endpoint(device)?;
    // SAFETY: a live object.
    unsafe {
        Ok((
            volume.GetMasterVolumeLevelScalar()?,
            volume.GetMute()?.as_bool(),
        ))
    }
}

fn mute(device: &IMMDevice, on: bool) -> Result<()> {
    // SAFETY: a live object. Without a context, everyone who listens is told.
    unsafe { endpoint(device)?.SetMute(on, std::ptr::null()) }
}

/// Copies a string that Windows gave us, and frees it.
fn taken(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: NUL-terminated, and it is ours to free. Nobody else has it.
    unsafe {
        let copy = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        copy
    }
}

struct Session {
    path: String,
    level: f32,
    muted: bool,
    control: ISimpleAudioVolume,
}

/// Browsers and games often have several sessions. For the user it is one program.
struct Program {
    id: String,
    name: String,
    sessions: Vec<Session>,
}

impl Program {
    fn state(&self) -> (f32, bool) {
        together(self.sessions.iter().map(|s| (s.level, s.muted)))
    }
}

/// As loud as its loudest sound, and muted if nothing is left to hear.
fn together(sessions: impl Iterator<Item = (f32, bool)>) -> (f32, bool) {
    sessions.fold((0.0, true), |(level, muted), (one, off)| {
        (level.max(one), muted && off)
    })
}

fn group(sessions: Vec<Session>) -> BTreeMap<String, Vec<Session>> {
    let mut programs = BTreeMap::<_, Vec<_>>::new();
    for session in sessions {
        programs
            .entry(session.path.to_lowercase())
            .or_default()
            .push(session);
    }
    programs
}

fn sessions(device: &IMMDevice) -> Result<Vec<Session>> {
    // SAFETY: live objects.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        // One that ends just now is no reason to miss the others.
        Ok((0..sessions.GetCount()?)
            .filter_map(|n| session(&sessions.GetSession(n).ok()?).ok()?)
            .collect())
    }
}

/// Nothing if it does not belong on a list of programs.
fn session(session: &IAudioSessionControl) -> Result<Option<Session>> {
    // SAFETY: live objects.
    unsafe {
        let details: IAudioSessionControl2 = session.cast()?;
        if session.GetState()? == AudioSessionStateExpired
            || details.IsSystemSoundsSession() == S_OK
        {
            return Ok(None);
        }
        let process = details.GetProcessId()?;
        if is_service(process) {
            return Ok(None);
        }
        // Some games do not let anyone look at their process, but the session knows them too.
        let path =
            path_of(process).or_else(|| program_in(&taken(details.GetSessionIdentifier().ok()?)));
        // Helpers of the sound driver play nothing either.
        let path = path.filter(|path| !path.to_lowercase().contains(r"\driverstore\"));
        let Some(path) = path else {
            return Ok(None);
        };
        let control: ISimpleAudioVolume = session.cast()?;
        Ok(Some(Session {
            path,
            level: control.GetMasterVolume()?,
            muted: control.GetMute()?.as_bool(),
            control,
        }))
    }
}

/// Out of `{device}|\Device\HarddiskVolume3\Games\game.exe%b{…}`.
fn program_in(identifier: &str) -> Option<String> {
    let (_, rest) = identifier.split_once('|')?;
    let (path, _) = rest.rsplit_once("%b")?;
    path.contains('\\').then(|| path.to_string())
}

/// Services live in a session of their own, where nobody ever sits. Their sounds, such as those of
/// a driver, are nothing that the user knows.
fn is_service(process: u32) -> bool {
    let mut session = u32::MAX;
    // SAFETY: a valid local.
    unsafe { ProcessIdToSessionId(process, &mut session) }.is_ok() && session == 0
}

fn path_of(process: u32) -> Option<String> {
    let mut path = [0; 1024];
    let mut len = path.len() as u32;
    // SAFETY: a buffer of the given length, and a handle of our own that we close.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result.ok()?;
    }
    String::from_utf16(path.get(..len as usize)?).ok()
}

/// What the user calls the program with this path.
fn name_of(path: &str) -> String {
    let file = path.rsplit('\\').next().unwrap_or_default();
    known(file)
        .map(String::from)
        .or_else(|| description(path).and_then(|text| tidy(&text)))
        .unwrap_or_else(|| stem_name(file))
}

/// Those that describe themselves badly.
fn known(file: &str) -> Option<&'static str> {
    Some(match file.to_ascii_lowercase().as_str() {
        // The second one plays the sound for the first.
        "applemusic.exe" | "amplibraryagent.exe" => "Apple Music",
        "msedgewebview2.exe" => "Web app",
        "java.exe" | "javaw.exe" => "Java",
        _ => return None,
    })
}

/// A file can say anything about itself, or nothing.
fn tidy(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|c| !c.is_control()).take(60).collect();
    let clean = clean.trim();
    let clean = clean.strip_suffix(".exe").unwrap_or(clean);
    (!clean.is_empty()).then(|| clean.to_string())
}

/// `my_game.exe` is `My game`.
fn stem_name(file: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let text = stem.replace('_', " ");
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => "Program".into(),
    }
}

/// The description in the properties of the file.
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the block has the size that Windows asked for. What `field` finds lies in it, and
    // is copied before it goes away.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        // Aligned for the numbers in it.
        let mut block = vec![0u32; (size as usize).div_ceil(4)];
        if size == 0 {
            return None;
        }
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;
        let block = block.as_ptr().cast::<c_void>();
        let (languages, bytes) = field(block, w!(r"\VarFileInfo\Translation"))?;
        if bytes < 4 {
            return None;
        }
        let languages = languages.cast::<u16>();
        let (language, letters) = (*languages, *languages.add(1));
        let name = format!(r"\StringFileInfo\{language:04x}{letters:04x}\FileDescription");
        let name = HSTRING::from(name);
        let (text, len) = field(block, PCWSTR(name.as_ptr()))?;
        let text = std::slice::from_raw_parts(text.cast::<u16>(), len as usize);
        let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end]))
    }
}

/// Where a part of the version information begins, and its length in its own unit.
///
/// # Safety
/// `block` must be whole version information, and `name` must end with NUL.
unsafe fn field(block: *const c_void, name: PCWSTR) -> Option<(*const c_void, u32)> {
    let (mut start, mut len) = (std::ptr::null_mut(), 0);
    // SAFETY: the caller promises it, and the locals are valid.
    let found = unsafe { VerQueryValueW(block, name, &mut start, &mut len) }.as_bool();
    (found && !start.is_null() && len > 0).then_some((start.cast_const(), len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percents_and_levels_are_the_same() {
        for value in 0..=100 {
            assert_eq!(percent(level(value)), value);
        }
        assert_eq!(level(255), 1.0);
        assert_eq!(percent(f32::NAN), 0);
    }

    #[test]
    fn a_program_is_as_loud_as_its_loudest_sound() {
        let together = |all: &[(f32, bool)]| super::together(all.iter().copied());
        assert_eq!(together(&[(0.5, true), (0.8, false)]), (0.8, false));
        assert_eq!(together(&[(0.5, true), (0.2, true)]), (0.5, true));
    }

    #[test]
    fn sessions_know_their_program() {
        let id = r"{0.0.0.00000000}.{ab}|\Device\HarddiskVolume3\A b\game.exe%b{00}";
        let path = r"\Device\HarddiskVolume3\A b\game.exe";
        assert_eq!(program_in(id).as_deref(), Some(path));
        assert_eq!(program_in("{0.0.0.00000000}.{ab}|#%b{00}"), None);
        assert_eq!(program_in(""), None);
    }

    #[test]
    fn names_are_readable() {
        assert_eq!(name_of(r"C:\Program Files\x\AppleMusic.exe"), "Apple Music");
        assert_eq!(name_of(r"C:\no such folder\my_game.exe"), "My game");
        assert_eq!(tidy(" Discord\0 ").as_deref(), Some("Discord"));
        assert_eq!(tidy("  "), None);
        assert_eq!(stem_name(""), "Program");
    }

    #[test]
    fn descriptions_come_from_the_file() {
        let explorer = description(r"C:\Windows\explorer.exe");
        assert!(explorer.is_some_and(|text| !text.is_empty()));
    }

    #[test]
    fn ids_reveal_no_path() {
        let id = short_id(r"c:\users\someone\game.exe");
        assert_eq!(id.len(), 16);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    /// It tells how many programs there are, but not which.
    #[test]
    #[ignore = "reads this machine"]
    fn read_for_real() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        // SAFETY: the thread belongs to this test.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        let mut volume = Volume::new();
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let mut now = volume.read();
            let took = started.elapsed();
            let apps = now["apps"].take();
            let apps = apps.as_array().unwrap();
            assert!(
                apps.iter()
                    .all(|app| !app["name"].as_str().unwrap().is_empty())
            );
            println!("{now}, {} programs, in {took:?}", apps.len());
        }
        let unknown = volume.act(Action::Volume(VolumeAction::App {
            id: "none".into(),
            percent: 50,
        }));
        assert_eq!(unknown, Err(NO_PROGRAM.into()));
    }
}
