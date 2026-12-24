//! Captures the first display and prints how quickly frames arrive.
//!
//! `cargo run --release -p media --example capture_stats -- [seconds] [--motion]`
//!
//! A still desktop produces few frames; `--motion` adds a small animated window.

use media::capture::{CaptureEvent, Capturer};
use media::{Gpu, MediaError, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const WINDOW_WIDTH: i32 = 320;
const WINDOW_HEIGHT: i32 = 60;
const BLOCK_WIDTH: i32 = 40;

fn main() -> Result<()> {
    let mut seconds = 10;
    let mut motion = false;
    for arg in std::env::args().skip(1) {
        match (arg.as_str(), arg.parse()) {
            ("--motion", _) => motion = true,
            (_, Ok(value)) => seconds = value,
            _ => {
                eprintln!("usage: capture_stats [seconds] [--motion]");
                std::process::exit(2);
            }
        }
    }
    // SAFETY: called before this process creates any window.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)? };

    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let animation = motion.then(|| scope.spawn(|| animate(&done)));
        let result = measure(Duration::from_secs(seconds), motion);
        done.store(true, Ordering::Relaxed);
        if let Some(Ok(Err(e))) = animation.map(|thread| thread.join()) {
            eprintln!("motion window failed: {e}");
        }
        result
    })
}

fn measure(duration: Duration, motion: bool) -> Result<()> {
    let gpu = Gpu::for_display(0)?;
    let mut capturer = Capturer::new(&gpu)?;
    let size = capturer.size();
    println!("GPU      {}", gpu.name);
    println!("Size     {}x{}", size.width, size.height);
    println!("Refresh  {} Hz", capturer.refresh_hz());

    let mut composed = Vec::new();
    let mut latency_ms = Vec::new();
    let mut idle = 0;
    let start = Instant::now();
    while start.elapsed() < duration {
        match capturer.next_frame(Duration::from_millis(100))? {
            CaptureEvent::Frame(frame) => {
                let times = frame.times;
                composed.push(times.composed);
                latency_ms.push((times.captured as f64 - times.composed as f64) / 1e6);
            }
            CaptureEvent::Idle => idle += 1,
            CaptureEvent::Resized(size) => println!("Resized  {}x{}", size.width, size.height),
        }
    }
    let elapsed = start.elapsed().as_secs_f64();

    println!(
        "Frames   {} in {elapsed:.1} s ({:.1} fps), {idle} idle waits",
        composed.len(),
        composed.len() as f64 / elapsed
    );
    if motion {
        // The window aims to change on every refresh. A longer gap means that Windows composed
        // nothing (the animation or the compositor ran late) or that we were too slow.
        let period = 1e9 / f64::from(capturer.refresh_hz());
        let empty: f64 = composed
            .windows(2)
            .map(|pair| ((pair[1] as f64 - pair[0] as f64) / period).round() - 1.0)
            .map(|gap| gap.max(0.0))
            .sum();
        println!("Gaps     {empty} refreshes without a new frame");
    }
    latency_ms.sort_by(f64::total_cmp);
    if let Some(max) = latency_ms.last() {
        let percentile = |p: f64| latency_ms[((latency_ms.len() - 1) as f64 * p).round() as usize];
        println!(
            "Composed to captured  p50 {:.3} ms, p95 {:.3} ms, max {max:.3} ms",
            percentile(0.50),
            percentile(0.95)
        );
    }
    Ok(())
}

/// Moves a block across a small window once per refresh until `done`.
fn animate(done: &AtomicBool) -> Result<()> {
    let output = Gpu::for_display(0)?.output;
    // SAFETY: the window, device context and brushes are created, used and freed on this thread.
    unsafe {
        let corner = output.GetDesc()?.DesktopCoordinates;
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("capture_stats"),
            WS_POPUP | WS_VISIBLE,
            corner.left,
            corner.top,
            WINDOW_WIDTH,
            WINDOW_HEIGHT,
            None,
            None,
            None,
            None,
        )?;
        let dc = GetDC(Some(window));
        if dc.is_invalid() {
            return Err(MediaError::Unsupported("no window device context".into()));
        }
        let background = CreateSolidBrush(COLORREF(0x0040_4040));
        let foreground = CreateSolidBrush(COLORREF(0x00C0_C0C0));
        let mut x = 0;
        while !done.load(Ordering::Relaxed) {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            let previous = block(x);
            x = (x + 2) % (WINDOW_WIDTH - BLOCK_WIDTH);
            FillRect(dc, &previous, background);
            FillRect(dc, &block(x), foreground);
            let _ = GdiFlush();
            if output.WaitForVBlank().is_err() {
                // The output is stale after a mode change; keep moving at a rough rate.
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        let _ = DeleteObject(background.into());
        let _ = DeleteObject(foreground.into());
        ReleaseDC(Some(window), dc);
        DestroyWindow(window)?;
    }
    Ok(())
}

fn block(x: i32) -> RECT {
    RECT {
        left: x,
        top: 0,
        right: x + BLOCK_WIDTH,
        bottom: WINDOW_HEIGHT,
    }
}
