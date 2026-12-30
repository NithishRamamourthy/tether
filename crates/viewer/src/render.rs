//! Decodes and shows frames. One thread does this for the whole life of the window, so the last
//! picture stays visible while a lost connection is restored.

use crate::meter::Meter;
use crate::panel::{Latest, Painter};
use crate::stats::Row;
use crate::{Result, Viewer, lock, window};
use media::decode::Decoder;
use media::handoff::Taken;
use media::present::Presenter;
use media::{Codec, DecodedFrame, Gpu};
use proto::wire::VideoCodec;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;

/// Longest wait for a frame before checking for a resized window.
const WAIT: Duration = Duration::from_millis(50);
/// Longest wait for the display before looking for a newer frame again.
const READY_INTERVAL: Duration = Duration::from_millis(1);

/// A graphics driver that restarts is back within seconds.
const RESTARTS: u32 = 20;
const RESTART_INTERVAL: Duration = Duration::from_millis(500);

pub fn run(viewer: &Arc<Viewer>) -> Result<()> {
    let mut restarts = None;
    loop {
        let started = Instant::now();
        let Err(error) = show(viewer, restarts.is_some()) else {
            return Ok(());
        };
        // Only what has worked for a while is worth another try.
        if started.elapsed() > Duration::from_secs(10) {
            restarts = Some(RESTARTS);
        }
        match &mut restarts {
            Some(left @ 1..) => *left -= 1,
            _ => return Err(error),
        }
        std::thread::sleep(RESTART_INTERVAL);
    }
}

/// Runs until the window closes (`Ok`) or something breaks. After a restart, the decoder needs a
/// new beginning.
fn show(viewer: &Arc<Viewer>, mut must_start_over: bool) -> Result<()> {
    let options = &viewer.options;
    let gpu = Gpu::for_display(options.display)?;
    let codec = match options.codec {
        VideoCodec::Hevc => Codec::Hevc,
        VideoCodec::Av1 => Codec::Av1,
    };
    let mut decoder = Decoder::new(&gpu, codec)?;
    let mut presenter = Presenter::new(&gpu, HWND(viewer.window as *mut _), options.present)?;
    // The newest decoded frame, until it is shown.
    let mut newest: Option<(DecodedFrame, Row)> = None;
    // What is on screen, to be drawn again when the window changes.
    let mut shown: Option<DecodedFrame> = None;
    let mut meter = Meter::new(viewer.clone());
    let _painter = Painter::start(&gpu, viewer.window, viewer.panel.clone(), move |open| {
        meter.measure(open)
    })?;
    let mut panel = Latest::default();
    // The window or the panel has changed since the last picture.
    let mut redraw = false;

    loop {
        // With a frame in hand, only look for a newer one; `ready` below does the waiting.
        let wait = if newest.is_some() {
            Duration::ZERO
        } else {
            WAIT
        };
        match viewer.frames.take_all(wait) {
            Taken::Closed => return Ok(()),
            Taken::TimedOut if newest.is_none() => {
                redraw |= window::take_redraw();
                redraw |= viewer.panel.update(&mut panel);
                // Only while no frames arrive; otherwise the next one brings the change along.
                // If the display is not ready, try later, because a frame may arrive meanwhile.
                if redraw && presenter.ready(Duration::ZERO) {
                    presenter.present_with(shown.as_ref(), panel.overlay.as_ref())?;
                    redraw = false;
                }
                continue;
            }
            Taken::TimedOut => {}
            // Later frames need earlier ones, so decode them all, but show only the newest.
            Taken::Items(frames) => {
                for arrived in frames {
                    if must_start_over && !arrived.frame.keyframe {
                        if let Some(link) = viewer.link() {
                            link.rejected(arrived.frame.id);
                        }
                        continue;
                    }
                    must_start_over = false;
                    let row = Row {
                        id: arrived.frame.id,
                        bytes: arrived.frame.data.len(),
                        keyframe: arrived.frame.keyframe,
                        times: arrived.frame.times,
                        received: arrived.received,
                    };
                    let decoded = match decoder.decode(&arrived.frame) {
                        Ok(decoded) => decoded,
                        Err(_) => {
                            gpu.check()?;
                            if let Some(link) = viewer.link() {
                                link.rejected(row.id);
                            }
                            continue;
                        }
                    };
                    if let Some((_, skipped)) = newest.take() {
                        lock(&viewer.stats).add(skipped);
                    }
                    let row = Row {
                        times: decoded.times,
                        ..row
                    };
                    newest = Some((decoded, row));
                }
            }
        }
        if newest.is_none() || !presenter.ready(READY_INTERVAL) {
            continue;
        }
        if let Some((frame, mut row)) = newest.take() {
            viewer.panel.update(&mut panel);
            redraw = false;
            let presented = presenter.present_with(Some(&frame), panel.overlay.as_ref())?;
            if let Some(mut presented) = presented {
                if options.wait_gpu {
                    presented = gpu.wait_idle()?;
                }
                row.times.presented = presented;
            }
            lock(&viewer.stats).add(row);
            shown = Some(frame);
        }
    }
}
