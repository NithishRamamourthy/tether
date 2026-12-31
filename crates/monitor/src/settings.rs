//! The driver's settings file, which says how many displays there are and what they offer.

use crate::folder::Folder;
use crate::modes::{RATES, SIZES};
use crate::{Mode, MonitorError, Result};
use std::path::{Path, PathBuf};

/// The driver looks here. The installer creates the folder.
const FOLDER: &str = r"C:\VirtualDisplayDriver";
/// One for each viewer that this machine serves at once.
pub const DISPLAYS: u32 = 4;
/// The sizes come from other machines, and must not fill the file without end.
const MOST_SIZES: usize = 100;

const FILE: &str = "vdd_settings.xml";

fn failed(error: std::io::Error) -> MonitorError {
    MonitorError::File(path().display().to_string(), error)
}

fn path() -> PathBuf {
    Path::new(FOLDER).join(FILE)
}

fn unusable() -> MonitorError {
    MonitorError::Settings(path().display().to_string())
}

fn folder() -> Result<Folder> {
    Folder::open(Path::new(FOLDER)).map_err(failed)
}

/// Makes the displays offer `mode` when the driver reads its settings again. Returns whether the
/// file had to change.
pub fn add(mode: Mode) -> Result<bool> {
    let folder = folder()?;
    let text = folder.read(FILE).map_err(failed)?;
    if blocks(&without_comments(&text), "resolution").count() >= MOST_SIZES {
        return Ok(false);
    }
    let new = with_mode(&text, mode).ok_or_else(unusable)?;
    if new == text {
        return Ok(false);
    }
    folder.replace(FILE, &new).map_err(failed)?;
    Ok(true)
}

/// Starts from the settings that come with the driver. Older ones are kept beside it.
pub fn create(text: &str) -> Result<()> {
    std::fs::create_dir_all(FOLDER).map_err(failed)?;
    let folder = folder()?;
    if folder.has(FILE) {
        let old = folder.read(FILE).map_err(failed)?;
        folder
            .replace("vdd_settings.before-tether.xml", &old)
            .map_err(failed)?;
    }
    folder.replace(FILE, text).map_err(failed)
}

/// Sets the file up for several displays, and keeps the old one beside it. Returns the old text.
pub fn prepare() -> Result<String> {
    let folder = folder()?;
    let text = folder.read(FILE).map_err(failed)?;
    let new = with_several(&text).ok_or_else(unusable)?;
    if new != text {
        folder
            .replace("vdd_settings.before-several.xml", &text)
            .and_then(|()| folder.replace(FILE, &new))
            .map_err(failed)?;
    }
    Ok(text)
}

/// How many displays the driver should have after its next start.
pub fn displays() -> Option<u32> {
    count(&folder().ok()?.read(FILE).ok()?)
}

pub fn write(text: &str) -> Result<()> {
    folder()?.replace(FILE, text).map_err(failed)
}

fn number(text: Option<&str>) -> Option<f64> {
    text?.trim().parse().ok()
}

fn count(text: &str) -> Option<u32> {
    let bare = without_comments(text);
    let monitors = blocks(&bare, "monitors").next()?;
    blocks(monitors, "count").next()?.trim().parse().ok()
}

/// Returns the settings for [`DISPLAYS`] displays with all the usual modes, or `None` if they
/// make no sense. Keeps what is there already.
pub fn with_several(text: &str) -> Option<String> {
    let mut text = with_usual_modes(text)?;
    if count(&text)? < DISPLAYS {
        let bare = without_comments(&text);
        let start = bare.find("<monitors>")?;
        let start = start + bare[start..].find("<count>")? + "<count>".len();
        let end = start + bare[start..].find("</count>")?;
        text.replace_range(start..end, &DISPLAYS.to_string());
    }
    Some(text)
}

/// Returns the settings with all the usual modes. How many displays there are stays as it is.
pub fn with_usual_modes(text: &str) -> Option<String> {
    let mut text = text.to_owned();
    for hz in RATES {
        let bare = without_comments(&text);
        if !blocks(&bare, "g_refresh_rate").any(|rate| number(Some(rate)) == Some(hz.into())) {
            let end = bare.rfind("</global>")?;
            text.insert_str(
                end,
                &format!("    <g_refresh_rate>{hz}</g_refresh_rate>\n    "),
            );
        }
    }
    for (width, height) in SIZES {
        let hz = RATES[0];
        text = with_mode(&text, Mode { width, height, hz })?;
    }
    Some(text)
}

/// Returns the settings with `mode` in them, or `None` if they make no sense.
pub fn with_mode(text: &str, mode: Mode) -> Option<String> {
    let bare = without_comments(text);
    let same = |text: Option<&str>, wanted: u32| number(text) == Some(f64::from(wanted));
    // These rates apply to every size.
    let everywhere = blocks(&bare, "g_refresh_rate").any(|rate| same(Some(rate), mode.hz));
    let known = blocks(&bare, "resolution").any(|block| {
        let field = |name| blocks(block, name).next();
        same(field("width"), mode.width)
            && same(field("height"), mode.height)
            && (everywhere || same(field("refresh_rate"), mode.hz))
    });
    let mut text = text.to_owned();
    if !known {
        let end = bare.rfind("</resolutions>")?;
        let Mode { width, height, hz } = mode;
        text.insert_str(
            end,
            &format!(
                "    <resolution><width>{width}</width><height>{height}</height>\
                 <refresh_rate>{hz}</refresh_rate></resolution>\n    "
            ),
        );
    }
    // Without this the driver paints the pointer into the picture, where it would lag.
    let text = text.replace(
        "<HardwareCursor>false</HardwareCursor>",
        "<HardwareCursor>true</HardwareCursor>",
    );
    with_direct3d_11(text)
}

/// Without the setting, version 26.12.3 of the driver uses Direct3D 12, which is new there. One
/// PC's AMD graphics driver crashed at every installation. Whether this was the reason is not
/// known, but nothing here needs it, and earlier versions only had Direct3D 11.
fn with_direct3d_11(mut text: String) -> Option<String> {
    let bare = without_comments(&text);
    let (open, close) = ("<D3D12SwapChain>", "</D3D12SwapChain>");
    if let Some(start) = bare.find(open).map(|at| at + open.len()) {
        let end = start + bare[start..].find(close)?;
        text.replace_range(start..end, "false");
    } else {
        let end = bare.rfind("</vdd_settings>")?;
        text.insert_str(end, &format!("<iddcx>{open}false{close}</iddcx>\n"));
    }
    Some(text)
}

/// Blanks the comments out, so that everything else stays where it is.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        let end = rest[start..]
            .find("-->")
            .map_or(rest.len(), |end| start + end + 3);
        out.push_str(&rest[..start]);
        out.extend(std::iter::repeat_n(' ', end - start));
        rest = &rest[end..];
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
        let usual = with_direct3d_11(TEXT.replace(">false<", ">true<")).unwrap();
        for hz in [60, 144] {
            assert_eq!(with_mode(TEXT, mode(1920, 1080, hz)).unwrap(), usual);
        }
    }

    #[test]
    fn direct3d_12_is_always_off() {
        let off = "<D3D12SwapChain>false</D3D12SwapChain>";
        // Without the setting the driver would use it.
        let new = with_mode(TEXT, mode(1920, 1080, 60)).unwrap();
        assert!(new.ends_with(&format!("<iddcx>{off}</iddcx>\n</vdd_settings>")));
        let on =
            "<!-- <D3D12SwapChain>true</D3D12SwapChain> --><D3D12SwapChain>true</D3D12SwapChain>";
        let text = TEXT.replace("</vdd_settings>", &format!("{on}</vdd_settings>"));
        let new = with_mode(&text, mode(1920, 1080, 60)).unwrap();
        assert_eq!(without_comments(&new).matches(off).count(), 1);
        assert!(!without_comments(&new).contains("<D3D12SwapChain>true<"));
        assert_eq!(with_mode(&new, mode(1920, 1080, 60)).unwrap(), new);
        // Also for those who allow several.
        assert!(with_several(SHIPPED).unwrap().contains(off));
    }

    #[test]
    fn nonsense_is_refused() {
        assert!(with_mode("", mode(1920, 1080, 60)).is_none());
        assert!(Mode::new(0, 1080, 60).is_none());
        assert!(Mode::new(1920, 1080, 0).is_none());
        assert_eq!(without_comments("a<!-- b"), "a      ");
        assert_eq!(without_comments("a<!--ä-->b"), "a         b");
    }

    /// The start of the file that comes with the driver.
    const SHIPPED: &str = "<?xml version='1.0' encoding='utf-8'?>
        <!-- Größe: <monitors><count>9</count></monitors> </resolutions> -->
        <vdd_settings><monitors>
        <count>1</count>
        </monitors><global>
        <g_refresh_rate>60</g_refresh_rate>
        <g_refresh_rate>144</g_refresh_rate>
        </global><resolutions>
        <resolution><width>1720</width><height>1080</height><refresh_rate>75</refresh_rate></resolution>
        </resolutions><!-- </resolutions> --></vdd_settings>";

    #[test]
    fn a_new_driver_has_one_display_until_several_are_allowed() {
        let one = with_usual_modes(SHIPPED).unwrap();
        assert_eq!(count(&one), Some(1));
        let several = with_several(&one).unwrap();
        assert_eq!(count(&several), Some(DISPLAYS));
        // Nothing else changes then.
        let count_of = |n: u32| format!("<count>{n}</count>");
        assert_eq!(several, one.replacen(&count_of(1), &count_of(DISPLAYS), 1));
    }

    #[test]
    fn several_displays_get_all_modes_once() {
        assert_eq!(count(SHIPPED), Some(1));
        let new = with_several(SHIPPED).unwrap();
        assert_eq!(count(&new), Some(DISPLAYS));
        // What the comment says stays as it is, and so does what was there.
        assert!(new.contains("Größe: <monitors><count>9</count>"));
        assert!(new.contains("<width>1720</width>"));
        for (width, height) in SIZES {
            for hz in RATES {
                assert_eq!(with_mode(&new, mode(width, height, hz)).unwrap(), new);
            }
        }
        let bare = without_comments(&new);
        assert_eq!(blocks(&bare, "g_refresh_rate").count(), RATES.len());
        assert_eq!(blocks(&bare, "resolution").count(), SIZES.len() + 1);
        assert!(bare.trim_end().ends_with("</vdd_settings>"));
        assert_eq!(with_several(&new).unwrap(), new);
    }

    #[test]
    fn more_displays_than_we_need_are_left_alone() {
        let more = SHIPPED.replace("<count>1<", "<count>6<");
        assert_eq!(count(&with_several(&more).unwrap()), Some(6));
        assert!(with_several("<vdd_settings></vdd_settings>").is_none());
        assert!(with_several(TEXT).is_none());
    }
}
