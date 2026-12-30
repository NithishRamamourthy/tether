//! Finds out why there is no sound, on one machine alone.

use crate::capture;
use crate::device::{DefaultDevice, SoundThread};
use crate::meters::Output;
use crate::programs;
use std::fmt::Write;
use std::time::Duration;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::IAudioClient;
use windows::Win32::Media::Audio::eRender;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::*;
use windows::core::{PWSTR, Result};

const LISTEN: Duration = Duration::from_secs(5);

/// Listens for a while in both ways, and describes what came of it. Changes nothing.
pub fn run() -> String {
    let (programs, device, output) = std::thread::scope(|scope| {
        let programs = scope.spawn(|| listen(programs::open));
        let device = scope.spawn(|| {
            listen(|| {
                let device = DefaultDevice::open(eRender)?.device;
                // SAFETY: a live object.
                unsafe { device.Activate(CLSCTX_ALL, None) }
            })
        });
        let _thread = SoundThread::new();
        std::thread::sleep(LISTEN / 2);
        let output = loudest();
        (programs.join(), device.join(), output)
    });
    let mut text = String::new();
    let mut line = |name: &str, value: String| {
        let _ = writeln!(text, "{name:<34}{value}");
    };
    let level = |result: std::thread::Result<Result<f32>>| match result {
        Ok(Ok(peak)) => format!("loudest {}", percent(peak)),
        Ok(Err(error)) => format!("fails: {error}"),
        Err(_) => "fails".into(),
    };
    match output {
        Ok(output) => {
            let muted = if output.muted { ", muted" } else { "" };
            line(
                "Output device",
                format!("volume {}{muted}", percent(output.volume)),
            );
            for program in &output.programs {
                let muted = if program.muted { ", muted" } else { "" };
                line(
                    &format!("  {}", name(program.process)),
                    format!(
                        "volume {}{muted}, playing at {}",
                        percent(program.volume),
                        percent(program.peak)
                    ),
                );
            }
        }
        Err(error) => line("Output device", format!("none: {error}")),
    }
    line("Recording the programs", level(programs));
    line("Recording the device", level(device));
    text
}

fn name(process: u32) -> String {
    if process == std::process::id() {
        return "this check itself".into();
    }
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: a valid buffer with its length, and a handle that is closed once.
    let found = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).and_then(|handle| {
            let path = PWSTR(path.as_mut_ptr());
            let result = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, path, &mut len);
            let _ = CloseHandle(handle);
            result
        })
    };
    let path = String::from_utf16_lossy(&path[..len as usize]);
    match (found, path.rsplit('\\').next()) {
        (Ok(()), Some(file)) => file.into(),
        _ => format!("process {process}"),
    }
}

fn percent(level: f32) -> String {
    format!("{:.2}%", level * 100.0)
}

fn listen(open: impl FnOnce() -> Result<IAudioClient>) -> Result<f32> {
    let _thread = SoundThread::new();
    capture::loudest(&open()?, LISTEN)
}

/// The mixer, with the loudest of a few looks for each program.
fn loudest() -> Result<Output> {
    let mut output = Output::read()?;
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(50));
        let now = Output::read()?;
        for program in &mut output.programs {
            for other in now.programs.iter().filter(|p| p.process == program.process) {
                program.peak = program.peak.max(other.peak);
            }
        }
    }
    Ok(output)
}
