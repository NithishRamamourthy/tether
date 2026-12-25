//! Decodes and shows frames. One thread does this for the whole life of the window, so the last
//! picture stays visible while a lost connection is restored.

use crate::stats::Row;
use crate::{Result, Viewer, lock, window};
use media::decode::Decoder;
use media::handoff::Taken;
use media::present::Presenter;
use media::{Codec, DecodedFrame, Gpu};
use proto::wire::VideoCodec;
use std::time::Duration;
use windows::Win32::Foundation::HWND;

/// Longest wait for a frame before checking for a resized window.
const WAIT: Duration = Duration::from_millis(50);
/// Longest wait for the display before looking for a newer frame again.
const READY_INTERVAL: Duration = Duration::from_millis(1);

pub fn run(viewer: &Viewer) -> Result<()> {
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
                if window::take_redraw()
                    && let Some(frame) = &shown
                {
                    presenter.present(frame)?;
                }
                continue;
            }
            Taken::TimedOut => {}
            // Later frames need earlier ones, so decode them all, but show only the newest.
            Taken::Items(frames) => {
                for arrived in frames {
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
            if let Some(mut presented) = presenter.present(&frame)? {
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
