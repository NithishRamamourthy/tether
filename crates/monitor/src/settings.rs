//! The driver's settings file, which lists the modes that the display offers.

use crate::{Mode, MonitorError, Result};
use std::path::{Path, PathBuf};

/// The driver looks here. The installer creates the folder.
const FOLDER: &str = r"C:\VirtualDisplayDriver";

pub fn path() -> PathBuf {
    Path::new(FOLDER).join("vdd_settings.xml")
}

/// Makes the display offer `mode`. Returns whether the file had to change.
pub fn add(mode: Mode) -> Result<bool> {
    let path = path();
    let failed = |e| MonitorError::File(path.display().to_string(), e);
    let text = std::fs::read_to_string(&path).map_err(failed)?;
    let new =
        with_mode(&text, mode).ok_or_else(|| MonitorError::Settings(path.display().to_string()))?;
    if new == text {
        return Ok(false);
    }
    write(&new)?;
    Ok(true)
}

/// Starts from the settings that come with the driver. Older ones are kept beside it.
pub fn create(original: &str, mode: Mode) -> Result<()> {
    let path = path();
    let failed = |e| MonitorError::File(path.display().to_string(), e);
    std::fs::create_dir_all(FOLDER).map_err(failed)?;
    if path.exists() {
        std::fs::copy(&path, path.with_extension("before-tether.xml")).map_err(failed)?;
    }
    let text = with_mode(original, mode)
        .ok_or_else(|| MonitorError::Settings(path.display().to_string()))?;
    write(&text)
}

fn write(text: &str) -> Result<()> {
    let path = path();
    let failed = |e| MonitorError::File(path.display().to_string(), e);
    // The driver must never read half a file.
    let temporary = path.with_extension("tether.tmp");
    std::fs::write(&temporary, text).map_err(failed)?;
    std::fs::rename(&temporary, &path).map_err(failed)
}

/// Returns the settings with `mode` in them, or `None` if they make no sense.
fn with_mode(text: &str, mode: Mode) -> Option<String> {
    let bare = without_comments(text);
    let same = |text: Option<&str>, wanted: u32| {
        text.and_then(|t| t.trim().parse::<f64>().ok()) == Some(f64::from(wanted))
    };
    // These rates apply to every size.
    let everywhere = blocks(&bare, "g_refresh_rate").any(|rate| same(Some(rate), mode.hz));
    let known = blocks(&bare, "resolution").any(|block| {
        let field = |name| blocks(block, name).next();
        same(field("width"), mode.width)
            && same(field("height"), mode.height)
            && (everywhere || same(field("refresh_rate"), mode.hz))
    });
    // Without this the driver paints the pointer into the picture, where it would lag.
    let text = text.replace(
        "<HardwareCursor>false</HardwareCursor>",
        "<HardwareCursor>true</HardwareCursor>",
    );
    if known {
        return Some(text);
    }
    let end = text.rfind("</resolutions>")?;
    let Mode { width, height, hz } = mode;
    Some(format!(
        "{}    <resolution><width>{width}</width><height>{height}</height>\
         <refresh_rate>{hz}</refresh_rate></resolution>\n    {}",
        &text[..end],
        &text[end..]
    ))
}

fn without_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        rest = rest[start..]
            .find("-->")
            .map_or("", |end| &rest[start + end + 3..]);
    }
    out + rest
}

/// What stands between each `<name>` and `</name>`.
fn blocks<'a>(text: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut rest = text;
    std::iter::from_fn(move || {
        let start = rest.find(&open)? + open.len();
        let end = start + rest[start..].find(&close)?;
        let block = &rest[start..end];
        rest = &rest[end + close.len()..];
        Some(block)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "<vdd_settings><global><!-- <g_refresh_rate>90</g_refresh_rate> -->
        <g_refresh_rate>60</g_refresh_rate></global><resolutions>
        <resolution><width>1920</width><height>1080</height><refresh_rate>144</refresh_rate></resolution>
        </resolutions><cursor><HardwareCursor>false</HardwareCursor></cursor></vdd_settings>";

    fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode::new(width, height, hz).unwrap()
    }

    #[test]
    fn a_missing_mode_is_added_once() {
        let wanted = mode(2880, 1800, 90);
        let new = with_mode(TEXT, wanted).unwrap();
        assert!(new.contains("<width>2880</width><height>1800</height><refresh_rate>90<"));
        assert_eq!(with_mode(&new, wanted).unwrap(), new);
        // A rate inside a comment does not count.
        assert_ne!(with_mode(&new, mode(1920, 1080, 90)).unwrap(), new);
    }

    #[test]
    fn known_modes_change_nothing_but_the_pointer() {
        for hz in [60, 144] {
            let new = with_mode(TEXT, mode(1920, 1080, hz)).unwrap();
            assert_eq!(new, TEXT.replace(">false<", ">true<"));
        }
    }

    #[test]
    fn nonsense_is_refused() {
        assert!(with_mode("", mode(1920, 1080, 60)).is_none());
        assert!(Mode::new(0, 1080, 60).is_none());
        assert!(Mode::new(1920, 1080, 0).is_none());
        assert_eq!(without_comments("a<!-- b"), "a");
    }
}
