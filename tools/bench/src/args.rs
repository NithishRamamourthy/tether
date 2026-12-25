//! Command line parsing.

use media::Codec;
use media::present::PresentMode;
use std::path::PathBuf;
use std::str::FromStr;

pub const HELP: &str = "\
Usage: cargo run --release -p bench -- loopback [options]

Captures, encodes, decodes and presents the desktop on this machine, then
reports the latency of each stage. Press Esc or close the window to stop early.

`bench motion --seconds N` only shows the animation, to give `tether host`
something to stream.

  --display N               Display to capture (default 0)
  --codec hevc|av1          Video codec (default hevc)
  --seconds N               Measured time, after the warm-up (default 20)
  --warmup N                Seconds left out of the statistics (default 2)
  --fps N                   Capture rate limit (default: the display's refresh rate)
  --bitrate N               Target in Mbps (default: 0.1 bits per pixel, 10 to 150)
  --present immediate|vsync Presentation mode (default immediate)
  --wait-gpu                Count a frame as presented once the GPU has finished it.
                            Truer latency, but it lowers the highest possible rate
  --csv PATH                Write one row per frame, and a .txt summary next to it
  --panel off|hidden|shown  The viewer's panel over the stream (default off). `hidden`
                            means that it could be opened, as in the app
  --no-motion               Do not open the animated window
  --fullscreen              Cover the display with the stream window
  -h, --help                Show this help";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelMode {
    Off,
    Hidden,
    Shown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub display: u32,
    pub codec: Codec,
    pub seconds: u32,
    pub warmup: u32,
    pub fps: Option<u32>,
    pub bitrate_mbps: Option<u32>,
    pub present: PresentMode,
    pub wait_gpu: bool,
    pub csv: Option<PathBuf>,
    pub motion: bool,
    pub fullscreen: bool,
    pub panel: PanelMode,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            display: 0,
            codec: Codec::Hevc,
            seconds: 20,
            warmup: 2,
            fps: None,
            bitrate_mbps: None,
            present: PresentMode::Immediate,
            wait_gpu: false,
            csv: None,
            motion: true,
            fullscreen: false,
            panel: PanelMode::Off,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Loopback(Options),
    Motion(Options),
}

pub fn parse(arguments: &[String]) -> Result<Command, String> {
    if arguments.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(Command::Help);
    }
    let mut arguments = arguments.iter();
    let command = match arguments.next().map(String::as_str) {
        Some("loopback") => Command::Loopback,
        Some("motion") => Command::Motion,
        Some(other) => return Err(format!("unknown command `{other}`; expected `loopback`")),
        None => return Err("missing command; expected `loopback`".into()),
    };

    let mut options = Options::default();
    while let Some(name) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .map(String::as_str)
                .filter(|v| !v.starts_with("--"))
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match name.as_str() {
            "--display" => options.display = number(name, value()?, 0, 63)?,
            "--codec" => {
                options.codec = match value()? {
                    "hevc" => Codec::Hevc,
                    "av1" => Codec::Av1,
                    other => return Err(format!("--codec must be hevc or av1, not `{other}`")),
                }
            }
            "--seconds" => options.seconds = number(name, value()?, 1, 3600)?,
            "--warmup" => options.warmup = number(name, value()?, 0, 600)?,
            "--fps" => options.fps = Some(number(name, value()?, 1, 1000)?),
            "--bitrate" => options.bitrate_mbps = Some(number(name, value()?, 1, 2000)?),
            "--present" => {
                options.present = match value()? {
                    "immediate" => PresentMode::Immediate,
                    "vsync" => PresentMode::Vsync,
                    other => {
                        return Err(format!(
                            "--present must be immediate or vsync, not `{other}`"
                        ));
                    }
                }
            }
            "--panel" => {
                options.panel = match value()? {
                    "off" => PanelMode::Off,
                    "hidden" => PanelMode::Hidden,
                    "shown" => PanelMode::Shown,
                    other => {
                        return Err(format!(
                            "--panel must be off, hidden or shown, not `{other}`"
                        ));
                    }
                }
            }
            "--csv" => options.csv = Some(csv_path(value()?)?),
            "--wait-gpu" => options.wait_gpu = true,
            "--no-motion" => options.motion = false,
            "--fullscreen" => options.fullscreen = true,
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    Ok(command(options))
}

fn number(name: &str, text: &str, min: u32, max: u32) -> Result<u32, String> {
    u32::from_str(text)
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("{name} must be a whole number from {min} to {max}, not `{text}`"))
}

fn csv_path(text: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(text);
    // The summary takes the same name with .txt, so the two must differ.
    if path.extension().is_none_or(|e| e != "csv") {
        return Err(format!(
            "--csv needs a file name ending in .csv, not `{text}`"
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Result<Command, String> {
        parse(
            &line
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn defaults() {
        assert_eq!(
            parse_line("loopback"),
            Ok(Command::Loopback(Options::default()))
        );
    }

    #[test]
    fn every_option() {
        let line = "loopback --display 1 --codec av1 --seconds 5 --warmup 0 --fps 90 \
                    --bitrate 60 --present vsync --csv out/a.csv --no-motion --fullscreen \
                    --panel shown";
        assert_eq!(
            parse_line(line),
            Ok(Command::Loopback(Options {
                display: 1,
                codec: Codec::Av1,
                seconds: 5,
                warmup: 0,
                fps: Some(90),
                bitrate_mbps: Some(60),
                present: PresentMode::Vsync,
                wait_gpu: false,
                csv: Some("out/a.csv".into()),
                motion: false,
                fullscreen: true,
                panel: PanelMode::Shown,
            }))
        );
    }

    #[test]
    fn help_wins_over_anything_else() {
        assert_eq!(parse_line("--help"), Ok(Command::Help));
        assert_eq!(parse_line("loopback --fps x -h"), Ok(Command::Help));
    }

    #[test]
    fn mistakes_name_the_problem() {
        for (line, expected) in [
            ("", "missing command"),
            ("lopback", "`lopback`"),
            ("loopback --nope", "`--nope`"),
            ("loopback --fps", "--fps needs a value"),
            ("loopback --fps --no-motion", "--fps needs a value"),
            ("loopback --fps 0", "from 1 to 1000"),
            ("loopback --seconds -3", "`-3`"),
            ("loopback --codec h264", "`h264`"),
            ("loopback --present fast", "`fast`"),
            ("loopback --csv out.txt", ".csv"),
            ("loopback --panel on", "`on`"),
        ] {
            let error = parse_line(line).unwrap_err();
            assert!(error.contains(expected), "{line}: {error}");
        }
    }
}
