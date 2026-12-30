//! A file that tells what this machine is and what has happened, for when something goes wrong.
//! Nothing is sent anywhere.

use crate::rights::known_folder;
use crate::settings::Settings;
use crate::vault;
use media::Gpu;
use std::fmt::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_System};

/// Writes it to the desktop, and returns where it is.
pub fn save(folder: &Path, settings: &Settings) -> crate::Result<PathBuf> {
    // SAFETY: a plain call.
    let t = unsafe { GetLocalTime() };
    let name = format!(
        "Tether report {:04}-{:02}-{:02} {:02}.{:02}.{:02}.txt",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let path = known_folder(&FOLDERID_Desktop)?.join(name);
    std::fs::write(&path, text(folder, settings))?;
    Ok(path)
}

fn text(folder: &Path, settings: &Settings) -> String {
    let mut text = String::from(
        "This is on your device only. It has names and network addresses of your devices, so look \
         it over before you give it to anyone.\n\n",
    );
    let _ = writeln!(text, "Tether {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(text, "{}", windows_version());
    for index in 0.. {
        let Ok(gpu) = Gpu::for_display(index) else {
            break;
        };
        let _ = write!(text, "Display {}: {}", index + 1, gpu.name);
        if let Ok(display) = gpu.display()
            && let Some(rect) = display.rect()
        {
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            let _ = write!(text, ", {width} x {height} at {} Hz", display.refresh_hz());
        }
        text.push('\n');
    }
    text.push_str("\n--- Settings\n");
    text.push_str(&settings.for_report());
    let machine = vault::folder().ok();
    for (title, folder) in [("Tether", Some(folder)), ("Service", machine.as_deref())] {
        let _ = writeln!(text, "\n--- {title}");
        // Normal users may not read what the service writes.
        match folder.and_then(vault::read_log) {
            Some(log) => text.push_str(&log),
            None => text.push_str("nothing to read\n"),
        }
    }
    text
}

fn windows_version() -> String {
    let Ok(system) = known_folder(&FOLDERID_System) else {
        return String::new();
    };
    let told = Command::new(system.join("cmd.exe"))
        .args(["/d", "/c", "ver"])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();
    told.map(|told| String::from_utf8_lossy(&told.stdout).trim().to_owned())
        .unwrap_or_default()
}
