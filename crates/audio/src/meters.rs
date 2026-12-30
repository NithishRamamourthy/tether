//! What Windows' volume mixer knows: who plays, how loudly, and whether it can be heard.

use crate::device::DefaultDevice;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::{Interface, Result};

/// Quieter than this, nobody would miss it.
const QUIET: f32 = 0.0005;

/// One program's sound on the usual output device.
#[derive(Debug, Clone, Copy)]
pub struct Program {
    pub process: u32,
    pub volume: f32,
    pub muted: bool,
    /// The loudest sample just now, where 1 is full level.
    pub peak: f32,
}

impl Program {
    fn is_heard(&self) -> bool {
        !self.muted && self.volume > 0.0 && self.peak > QUIET
    }
}

#[derive(Debug)]
pub struct Output {
    pub volume: f32,
    pub muted: bool,
    pub peak: f32,
    pub programs: Vec<Program>,
}

impl Output {
    /// The usual output device, as it is now. The thread needs a `SoundThread`.
    pub fn read() -> Result<Self> {
        let device = DefaultDevice::open(eRender)?.device;
        // SAFETY: live objects and valid locals.
        unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let meter: IAudioMeterInformation = device.Activate(CLSCTX_ALL, None)?;
            Ok(Self {
                volume: volume.GetMasterVolumeLevelScalar()?,
                muted: volume.GetMute()?.as_bool(),
                peak: meter.GetPeakValue()?,
                // The device's own meter has to do if Windows does not list the programs.
                programs: programs(&device).unwrap_or_default(),
            })
        }
    }

    /// Whether anything but process `own` plays something that a recording should contain.
    pub fn others_play(&self, own: u32) -> bool {
        let we_play = self
            .programs
            .iter()
            .any(|p| p.process == own && p.peak > 0.0);
        self.programs
            .iter()
            .any(|p| p.process != own && p.is_heard())
            || (!we_play && self.peak > QUIET)
    }

    pub fn is_mute(&self) -> bool {
        self.muted || self.volume == 0.0
    }
}

fn programs(device: &IMMDevice) -> Result<Vec<Program>> {
    // SAFETY: live objects.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        let read = |n| -> Result<Program> {
            let session: IAudioSessionControl2 = sessions.GetSession(n)?.cast()?;
            let volume: ISimpleAudioVolume = session.cast()?;
            Ok(Program {
                process: session.GetProcessId()?,
                volume: volume.GetMasterVolume()?,
                muted: volume.GetMute()?.as_bool(),
                peak: session.cast::<IAudioMeterInformation>()?.GetPeakValue()?,
            })
        };
        // One that ends just now is no reason to miss the others.
        Ok((0..sessions.GetCount()?)
            .filter_map(|n| read(n).ok())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_others_audibly_play_counts() {
        let program = |process, peak, muted| Program {
            process,
            volume: 1.0,
            muted,
            peak,
        };
        let play = |peak, programs: &[Program]| {
            Output {
                volume: 0.0,
                muted: true,
                peak,
                programs: programs.to_vec(),
            }
            .others_play(1)
        };
        assert!(play(0.0, &[program(2, 0.5, false)]));
        assert!(!play(0.0, &[program(2, 0.5, true)]));
        assert!(!play(0.0, &[program(2, 0.0, false)]));
        assert!(!play(0.5, &[program(1, 0.5, false)]));
        assert!(play(0.5, &[]));
        assert!(!play(0.0, &[]));
    }
}
