//! The printed table and the CSV file.

use crate::stats::{Outcome, Percentiles, Row, Summary, Window};
use media::clock::Ns;
use media::present::PresentMode;
use media::{Codec, Size};
use std::fmt::Write;

const TARGET_P50: Ns = 16_000_000;
const TARGET_P95: Ns = 25_000_000;

/// The conditions of a run.
pub struct Context {
    pub gpu: String,
    pub size: Size,
    pub refresh_hz: u32,
    pub codec: Codec,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub present: PresentMode,
    /// `presented` was taken after the GPU finished, not when `Present` returned.
    pub wait_gpu: bool,
    pub fullscreen: bool,
    pub release: bool,
    /// Rate of the motion window, if there was one.
    pub motion_fps: Option<f64>,
}

/// How often and how long the host waited for a slow viewer before capturing.
pub struct Holds {
    pub count: usize,
    pub longest_ms: f64,
}

pub fn render(
    context: &Context,
    summary: &Summary,
    holds: &Holds,
    resizes: usize,
    measured_seconds: f64,
) -> String {
    let mut out = String::new();
    // Writing to a String cannot fail.
    let _ = write_report(&mut out, context, summary, holds, resizes, measured_seconds);
    out
}

fn write_report(
    out: &mut String,
    c: &Context,
    s: &Summary,
    holds: &Holds,
    resizes: usize,
    seconds: f64,
) -> std::fmt::Result {
    writeln!(out, "Loopback latency benchmark")?;
    if !c.release {
        writeln!(
            out,
            "\n*** DEBUG BUILD: THESE NUMBERS ARE NOT VALID. Use cargo run --release. ***\n"
        )?;
    }
    let codec = match c.codec {
        Codec::Hevc => "HEVC",
        Codec::Av1 => "AV1",
        Codec::H264 => "H.264",
    };
    let present = match c.present {
        PresentMode::Immediate => "immediate",
        PresentMode::Vsync => "vsync",
    };
    let motion = c
        .motion_fps
        .map_or("off".into(), |fps| format!("drawn at {fps:.1} fps"));
    writeln!(out, "  GPU       {}", c.gpu)?;
    writeln!(
        out,
        "  Display   {}x{} at {} Hz",
        c.size.width, c.size.height, c.refresh_hz
    )?;
    writeln!(
        out,
        "  Stream    {codec}, limit {} fps, target {} Mbps",
        c.fps, c.bitrate_mbps
    )?;
    writeln!(
        out,
        "  Present   {present}, {}",
        if c.fullscreen {
            "fullscreen"
        } else {
            "windowed"
        }
    )?;
    writeln!(out, "  Motion    {motion}")?;
    writeln!(
        out,
        "  Build     {}",
        if c.release { "release" } else { "debug" }
    )?;
    writeln!(out, "  Measured  {seconds:.1} s after the warm-up\n")?;

    writeln!(
        out,
        "  {:<24}{:>8}{:>9}{:>9}{:>9}{:>9}",
        "Latency in ms", "frames", "p50", "p95", "p99", "max"
    )?;
    for stage in &s.stages {
        write!(out, "  {:<24}{:>8}", stage.name, stage.samples)?;
        match stage.latency {
            Some(l) => writeln!(
                out,
                "{:>9.2}{:>9.2}{:>9.2}{:>9.2}",
                ms(l.p50),
                ms(l.p95),
                ms(l.p99),
                ms(l.max)
            )?,
            None => writeln!(out, "{:>9}{:>9}{:>9}{:>9}", "-", "-", "-", "-")?,
        }
    }
    if s.backwards > 0 {
        writeln!(
            out,
            "  Warning: {} stage times ran backwards and were left out.",
            s.backwards
        )?;
    }

    // Every captured frame is encoded, so the two counts are the same.
    writeln!(
        out,
        "\n  Frames    {} captured and encoded ({} keyframes), {} decoded, {} presented",
        s.encoded, s.keyframes, s.decoded, s.presented
    )?;
    writeln!(
        out,
        "  Dropped   {} decoded but replaced by a newer frame, {} not decoded",
        s.superseded, s.not_decoded
    )?;
    writeln!(
        out,
        "  Held back {} captures waited for a slow viewer, longest {:.2} ms",
        holds.count, holds.longest_ms
    )?;
    writeln!(out, "  Resizes   {resizes} in the whole run")?;
    writeln!(
        out,
        "  Achieved  {:.1} fps presented, {:.1} Mbps, {:.0} bytes per frame\n",
        s.fps, s.bitrate_mbps, s.average_bytes
    )?;

    writeln!(out, "  {}\n", verdict(s.captured_to_presented, c.release))?;
    writeln!(
        out,
        "  Loopback has no network, so a real connection adds to these numbers.\n  {}\n  \
         Light leaves the screen later still.",
        if c.wait_gpu {
            "`presented` means that the GPU finished drawing the frame."
        } else {
            "`presented` means that the Present call returned. The GPU may still be working,\n  \
             so real latency is higher; use --wait-gpu to include that."
        }
    )
}

fn verdict(latency: Option<Percentiles>, release: bool) -> String {
    let Some(l) = latency else {
        return "Target    NO DATA: no frame was captured and presented while measuring".into();
    };
    let result = if !release {
        "NOT VALID (debug build)"
    } else if l.p50 <= TARGET_P50 && l.p95 <= TARGET_P95 {
        "PASS"
    } else {
        "FAIL"
    };
    format!(
        "Target    {result}: captured -> presented p50 {:.2} ms (limit {:.0}), p95 {:.2} ms (limit {:.0})",
        ms(l.p50),
        ms(TARGET_P50),
        ms(l.p95),
        ms(TARGET_P95)
    )
}

fn ms(ns: Ns) -> f64 {
    ns as f64 / 1e6
}

/// One line per encoded frame, warm-up included. A time that was not recorded is left empty.
pub fn csv(rows: &[Row], window: Window) -> String {
    let mut out = String::from(
        "id,composed_ns,captured_ns,encoded_ns,decoded_ns,presented_ns,bytes,keyframe,outcome,measured\n",
    );
    let time = |t: Ns| if t == 0 { String::new() } else { t.to_string() };
    for row in rows {
        let t = &row.times;
        let outcome = match row.outcome {
            Outcome::NotDecoded => "not_decoded",
            Outcome::Superseded => "superseded",
            Outcome::Presented => "presented",
        };
        // Writing to a String cannot fail.
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{outcome},{}",
            row.id,
            time(t.composed),
            time(t.captured),
            time(t.encoded),
            time(t.decoded),
            time(t.presented),
            row.bytes,
            u8::from(row.keyframe),
            u8::from(window.contains(t.captured)),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::summarize;
    use media::FrameTimes;

    #[test]
    fn csv_has_a_line_per_frame_and_blanks_for_unset_times() {
        let shown = Row {
            id: 7,
            times: FrameTimes {
                composed: 10,
                captured: 20,
                encoded: 30,
                decoded: 40,
                presented: 50,
            },
            bytes: 1234,
            keyframe: true,
            outcome: Outcome::Presented,
        };
        let skipped = Row {
            id: 8,
            times: FrameTimes {
                captured: 60,
                encoded: 70,
                decoded: 80,
                ..Default::default()
            },
            bytes: 9,
            keyframe: false,
            outcome: Outcome::Superseded,
        };
        let text = csv(&[shown, skipped], Window { start: 30, end: 90 });
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], "7,10,20,30,40,50,1234,1,presented,0");
        assert_eq!(lines[2], "8,,60,70,80,,9,0,superseded,1");
        let columns = |line: &str| line.split(',').count();
        assert!(lines.iter().all(|line| columns(line) == 10));
    }

    fn latency(p50: Ns, p95: Ns) -> Option<Percentiles> {
        Some(Percentiles {
            p50,
            p95,
            p99: p95,
            max: p95,
        })
    }

    #[test]
    fn verdict_needs_both_limits_and_a_release_build() {
        assert!(verdict(latency(TARGET_P50, TARGET_P95), true).contains("PASS"));
        assert!(verdict(latency(TARGET_P50 + 1, TARGET_P95), true).contains("FAIL"));
        assert!(verdict(latency(TARGET_P50, TARGET_P95 + 1), true).contains("FAIL"));
        assert!(verdict(latency(1, 1), false).contains("NOT VALID"));
        assert!(verdict(None, true).contains("NO DATA"));
    }

    #[test]
    fn a_debug_build_is_called_out() {
        let context = Context {
            gpu: "Test GPU".into(),
            size: Size {
                width: 640,
                height: 480,
            },
            refresh_hz: 60,
            codec: Codec::Av1,
            fps: 60,
            bitrate_mbps: 10,
            present: PresentMode::Vsync,
            wait_gpu: false,
            fullscreen: false,
            release: false,
            motion_fps: None,
        };
        let holds = Holds {
            count: 0,
            longest_ms: 0.0,
        };
        let empty = summarize(&[], Window { start: 0, end: 0 });
        let text = render(&context, &empty, &holds, 0, 0.0);
        assert!(text.contains("DEBUG BUILD"));
        assert!(text.contains("640x480 at 60 Hz"));
        assert!(!text.contains("NaN"));
    }
}
