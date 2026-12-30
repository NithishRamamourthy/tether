//! Follows the pointer, so that the viewer can show it without waiting for video.
//!
//! It asks Windows directly instead of using the screen capture. That also works while nothing
//! on the screen changes, and while the pointer is on another display.

use crate::Result;
use crate::desktop::Follower;
use crate::shared::{Shared, lock};
use input::cursor;
use proto::wire::{Control, CursorShape, CursorState};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSOR_SUPPRESSED, CURSORINFO, GetCursorInfo, HCURSOR,
};

const INTERVAL: Duration = Duration::from_millis(2);
/// How often to check whether the display has moved or changed its resolution.
const DISPLAY_INTERVAL: Duration = Duration::from_millis(500);
/// The same for a window, which is moved more often. Clicks have to follow it.
const WINDOW_INTERVAL: Duration = Duration::from_millis(20);
/// The same, while the display is missing.
const MISSING_INTERVAL: Duration = Duration::from_millis(100);
/// A change of resolution can hide a display for a moment.
const MISSING_CHECKS: u32 = 3;
/// Attempts to bring a display back, unless it stayed for a while in between. Then something
/// here keeps taking it away.
const MAX_RETURNS: u32 = 5;
const GOOD_WHILE: Duration = Duration::from_secs(10);

/// The viewer keeps at least this many shapes.
const MAX_KNOWN: usize = 64;

/// The shapes that the viewer has.
#[derive(Default)]
struct Shapes {
    known: Vec<CursorShape>,
    last_id: u32,
    /// The current one's handle and id. The id is zero if it could not be read.
    current: Option<(HCURSOR, u32)>,
    blank: bool,
}

impl Shapes {
    /// Returns the id for a pointer image, after sending it if the viewer does not have it.
    fn id_of(&mut self, handle: HCURSOR, say: &UnboundedSender<Control>) -> u32 {
        if let Some((current, id)) = self.current
            && current == handle
        {
            return id;
        }
        let id = self.look_up(handle, say);
        self.current = Some((handle, id));
        id
    }

    fn look_up(&mut self, handle: HCURSOR, say: &UnboundedSender<Control>) -> u32 {
        let Some(mut shape) = cursor::read(handle) else {
            self.blank = false;
            return 0;
        };
        self.blank = cursor::is_blank(&shape);
        for known in &self.known {
            shape.id = known.id;
            if *known == shape {
                return known.id;
            }
        }
        if self.known.len() >= MAX_KNOWN {
            self.known.clear();
        }
        self.last_id += 1;
        shape.id = self.last_id;
        self.known.push(shape.clone());
        let _ = say.send(Control::CursorShape(shape));
        self.last_id
    }
}

pub fn run(shared: &Shared, say: &UnboundedSender<Control>) -> Result<()> {
    let mut shapes = Shapes::default();
    let mut checked: Option<Instant> = None;
    let mut chosen = (shared.chosen(), shared.window());
    let mut missing = 0;
    let mut returns = 0;
    let mut returned = Instant::now();
    let mut desktop = Follower::default();
    while !shared.stopping() {
        desktop.follow();
        let interval = if missing > 0 {
            MISSING_INTERVAL
        } else if shared.window().is_some() {
            WINDOW_INTERVAL
        } else {
            DISPLAY_INTERVAL
        };
        let now_chosen = (shared.chosen(), shared.window());
        if now_chosen != chosen || checked.is_none_or(|at| at.elapsed() >= interval) {
            chosen = now_chosen;
            checked = Some(Instant::now());
            // A program may have changed the image behind the same handle.
            shapes.current = None;
            // Displays come and go, for example when a driver restarts.
            if let Some(rect) = shared.place() {
                *lock(&shared.display) = Some(rect);
                missing = 0;
                if returned.elapsed() > GOOD_WHILE {
                    returns = 0;
                }
            } else if shared.shown.second.is_some() || shared.shown.stands_in {
                missing += 1;
                if missing >= MISSING_CHECKS {
                    // If someone here removed it, asking for it again would undo that.
                    if returns >= MAX_RETURNS || !shared.options.second.bring_back(shared.device) {
                        let _ = say.send(Control::Removed);
                        return Ok(());
                    }
                    missing = 0;
                    returns += 1;
                    returned = Instant::now();
                }
            }
        }
        let display = *lock(&shared.display);
        // Windows denies this while it shows the lock screen or a permission prompt.
        if let Some(display) = display
            && let Some((visible, handle, point)) = pointer()
        {
            let (x, y) = position(point, display);
            let shape = shapes.id_of(handle, say);
            let state = CursorState {
                visible: visible && !shapes.blank,
                inside: contains(display, point),
                shape,
                x,
                y,
            };
            let previous = std::mem::replace(&mut *lock(&shared.cursor), state);
            // Usually the viewer moves the pointer itself, so movements need no message. On a
            // second monitor the mouse of this machine does.
            let same_look = (previous.visible, previous.shape) == (state.visible, state.shape);
            if !same_look || shared.shown.second.is_some() && previous != state {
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

fn contains(display: RECT, point: POINT) -> bool {
    (display.left..display.right).contains(&point.x)
        && (display.top..display.bottom).contains(&point.y)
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
    use tokio::sync::mpsc::unbounded_channel;
    use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_IBEAM, LoadCursorW};

    #[test]
    fn each_shape_is_sent_once() {
        let (say, mut said) = unbounded_channel();
        let mut shapes = Shapes::default();
        // SAFETY: loads pointers that are part of Windows.
        let [arrow, beam] =
            [IDC_ARROW, IDC_IBEAM].map(|name| unsafe { LoadCursorW(None, name) }.unwrap());
        let ids: Vec<u32> = [arrow, beam, beam, arrow, beam]
            .iter()
            .map(|&handle| shapes.id_of(handle, &say))
            .collect();
        assert_eq!(ids, [1, 2, 2, 1, 2]);
        for id in 1..=2 {
            assert!(matches!(said.try_recv(), Ok(Control::CursorShape(s)) if s.id == id));
        }
        assert!(said.try_recv().is_err());
    }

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
        assert!(contains(display, POINT { x: -1, y: 1179 }));
        assert!(!contains(display, POINT { x: 0, y: 500 }));
    }
}
