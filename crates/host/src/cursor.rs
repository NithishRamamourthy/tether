//! Follows the pointer, so that the viewer can show it without waiting for video.
//!
//! It asks Windows directly instead of using the screen capture. That also works while nothing
//! on the screen changes, and while the pointer is on another display.

use crate::Result;
use crate::shared::{Shared, lock};
use media::Display;
use proto::wire::CursorState;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSOR_SUPPRESSED, CURSORINFO, GetCursorInfo, HCURSOR,
};

const INTERVAL: Duration = Duration::from_millis(2);
/// How often to check whether the display has moved or changed its resolution.
const DISPLAY_INTERVAL: Duration = Duration::from_millis(500);

pub fn run(shared: &Shared) -> Result<()> {
    let mut checked: Option<Instant> = None;
    while !shared.stopping() {
        if checked.is_none_or(|at| at.elapsed() >= DISPLAY_INTERVAL) {
            checked = Some(Instant::now());
            // Displays come and go, for example when a driver restarts.
            if let Some(rect) = Display::find(shared.options.display)
                .ok()
                .and_then(|d| d.rect())
            {
                *lock(&shared.display) = Some(rect);
            }
        }
        let display = *lock(&shared.display);
        // Windows denies this while it shows the lock screen or a permission prompt.
        if let Some(display) = display
            && let Some((visible, _, point)) = pointer()
        {
            let (x, y) = position(point, display);
            let state = CursorState {
                visible,
                shape: 0,
                x,
                y,
            };
            let previous = std::mem::replace(&mut *lock(&shared.cursor), state);
            // The viewer moves the pointer itself, so movements need no message.
            if (previous.visible, previous.shape) != (state.visible, state.shape) {
                shared.send_status();
            }
        }
        thread::sleep(INTERVAL);
    }
    Ok(())
}

/// Whether programs let the pointer show, its image, and its position on the desktop.
fn pointer() -> Option<(bool, HCURSOR, POINT)> {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a valid structure that states its size.
    unsafe { GetCursorInfo(&mut info) }.ok()?;
    // After a touch, Windows itself hides it until the mouse moves. No program wants that.
    let visible = match info.flags {
        CURSOR_SHOWING => !info.hCursor.is_invalid(),
        flags => flags == CURSOR_SUPPRESSED,
    };
    Some((visible, info.hCursor, info.ptScreenPos))
}

/// Position in the picture, where 65535 is the last pixel.
fn position(point: POINT, display: RECT) -> (u16, u16) {
    let scale = |at: i32, start: i32, end: i32| {
        let last = i64::from((end - start - 1).max(1));
        let at = i64::from(at - start).clamp(0, last);
        ((at * 65535 + last / 2) / last) as u16
    };
    (
        scale(point.x, display.left, display.right),
        scale(point.y, display.top, display.bottom),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_relative_to_the_display() {
        let display = RECT {
            left: -1920,
            top: 100,
            right: 0,
            bottom: 1180,
        };
        let at = |x, y| position(POINT { x, y }, display);
        assert_eq!(at(-1920, 100), (0, 0));
        assert_eq!(at(-1, 1179), (65535, 65535));
        assert_eq!(at(500, 0), (65535, 0));
    }
}
