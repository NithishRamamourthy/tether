//! Where the displays of this computer are, and where its desktop ends.

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::core::BOOL;

/// One end of a desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Above => Self::Below,
            Self::Below => Self::Above,
        }
    }
}

/// How far inside the edge the pointer arrives, so that it does not leave again at once.
const INSET: i32 = 2;

/// The displays, in desktop pixels.
#[derive(Clone, Debug, Default)]
pub struct Monitors(Vec<RECT>);

fn holds(monitor: &RECT, at: POINT) -> bool {
    (monitor.left..monitor.right).contains(&at.x) && (monitor.top..monitor.bottom).contains(&at.y)
}

fn inside(monitor: &RECT, at: POINT) -> POINT {
    POINT {
        x: at
            .x
            .clamp(monitor.left, (monitor.right - 1).max(monitor.left)),
        y: at
            .y
            .clamp(monitor.top, (monitor.bottom - 1).max(monitor.top)),
    }
}

/// The part of the way from `start` to `end`, of 65535.
fn part(at: i32, start: i32, end: i32) -> u16 {
    let last = i64::from((end - start - 1).max(1));
    ((i64::from(at - start).clamp(0, last) * 65535 + last / 2) / last) as u16
}

fn pixel(part: u16, start: i32, end: i32) -> i32 {
    let last = i64::from((end - start - 1).max(0));
    start + ((i64::from(part) * last + 32767) / 65535) as i32
}

impl Monitors {
    pub fn now() -> Self {
        extern "system" fn add(_: HMONITOR, _: HDC, rect: *mut RECT, all: LPARAM) -> BOOL {
            // SAFETY: Windows passes a valid rectangle, and the address that is given below.
            unsafe { (*(all.0 as *mut Vec<RECT>)).push(*rect) };
            BOOL(1)
        }
        let mut all = Vec::new();
        // SAFETY: the callback gets the address of a local that outlives the call.
        let _ =
            unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut all as isize)) };
        Self(all)
    }

    fn at(&self, at: POINT) -> Option<&RECT> {
        self.0.iter().find(|monitor| holds(monitor, at))
    }

    /// The point itself, or else the closest one that a display has.
    pub fn nearest(&self, at: POINT) -> POINT {
        let distance = |p: &POINT| {
            let (dx, dy) = (i64::from(p.x - at.x), i64::from(p.y - at.y));
            dx * dx + dy * dy
        };
        let all = self.0.iter().map(|monitor| inside(monitor, at));
        all.min_by_key(distance).unwrap_or(at)
    }

    /// Whether a pointer at `from` that wants to go to `to` runs into the end of the desktop at
    /// this side: how many pixels too far, and at which part of the edge.
    pub fn beyond(&self, from: POINT, to: POINT, side: Side) -> Option<(i32, u16)> {
        let monitor = self.at(from)?;
        let along = inside(monitor, to);
        let (too_far, next, part) = match side {
            Side::Left => (
                monitor.left - to.x,
                POINT {
                    x: monitor.left - 1,
                    ..along
                },
                part(along.y, monitor.top, monitor.bottom),
            ),
            Side::Right => (
                to.x - monitor.right + 1,
                POINT {
                    x: monitor.right,
                    ..along
                },
                part(along.y, monitor.top, monitor.bottom),
            ),
            Side::Above => (
                monitor.top - to.y,
                POINT {
                    y: monitor.top - 1,
                    ..along
                },
                part(along.x, monitor.left, monitor.right),
            ),
            Side::Below => (
                to.y - monitor.bottom + 1,
                POINT {
                    y: monitor.bottom,
                    ..along
                },
                part(along.x, monitor.left, monitor.right),
            ),
        };
        (too_far > 0 && self.at(next).is_none()).then_some((too_far, part))
    }

    /// Where the pointer appears when it comes in at this side.
    pub fn entry(&self, side: Side, part: u16) -> Option<POINT> {
        let outermost = self.0.iter().max_by_key(|m| {
            let (reach, length) = match side {
                Side::Left => (-m.left, m.bottom - m.top),
                Side::Right => (m.right, m.bottom - m.top),
                Side::Above => (-m.top, m.right - m.left),
                Side::Below => (m.bottom, m.right - m.left),
            };
            (reach, length)
        })?;
        let across = pixel(part, outermost.left, outermost.right);
        let down = pixel(part, outermost.top, outermost.bottom);
        let (x, y) = match side {
            Side::Left => (outermost.left + INSET, down),
            Side::Right => (outermost.right - 1 - INSET, down),
            Side::Above => (across, outermost.top + INSET),
            Side::Below => (across, outermost.bottom - 1 - INSET),
        };
        Some(inside(outermost, POINT { x, y }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    fn monitors(all: &[(i32, i32, i32, i32)]) -> Monitors {
        let rect = |&(left, top, right, bottom): &_| RECT {
            left,
            top,
            right,
            bottom,
        };
        Monitors(all.iter().map(rect).collect())
    }

    #[test]
    fn a_desktop_ends_only_where_no_display_follows() {
        let two = monitors(&[(0, 0, 1920, 1080), (1920, 200, 3840, 1280)]);
        let right = |from, to| two.beyond(from, to, Side::Right);
        assert_eq!(right(at(1919, 500), at(1950, 500)), None);
        // Above the second display, the first one ends.
        assert_eq!(right(at(1919, 0), at(1950, -3)), Some((31, 0)));
        assert_eq!(right(at(3839, 1279), at(3841, 1279)), Some((2, 65535)));
        assert_eq!(right(at(3839, 700), at(3839, 700)), None);
        assert_eq!(right(at(3839, 700), at(3000, 700)), None);
        assert_eq!(right(at(9000, 700), at(9001, 700)), None);
        let left = two.beyond(at(0, 540), at(-5, 540), Side::Left);
        assert_eq!(left.map(|(far, _)| far), Some(5));
        assert!(two.beyond(at(5, 1079), at(5, 1080), Side::Below).is_some());
        assert!(two.beyond(at(5, 0), at(5, -1), Side::Above).is_some());
    }

    #[test]
    fn the_pointer_arrives_at_the_same_height_and_stays() {
        let laptop = monitors(&[(0, 0, 2880, 1800)]);
        for side in [Side::Left, Side::Right, Side::Above, Side::Below] {
            for part in [0, 20000, 65535] {
                let entry = laptop.entry(side, part).unwrap();
                assert_eq!(laptop.nearest(entry), entry);
                assert_eq!(laptop.beyond(entry, entry, side), None);
            }
        }
        assert_eq!(laptop.entry(Side::Left, 32768), Some(at(2, 900)));
        let two = monitors(&[(0, 0, 1920, 1080), (-1280, 0, 0, 720)]);
        assert_eq!(two.entry(Side::Left, 65535), Some(at(-1278, 719)));
        assert_eq!(Monitors::default().entry(Side::Left, 0), None);
    }

    #[test]
    fn the_part_of_an_edge_survives_the_way() {
        for y in [0, 1, 333, 1079] {
            assert_eq!(pixel(part(y, 0, 1080), 0, 1080), y);
        }
        assert_eq!(part(5, 5, 6), 0);
    }

    #[test]
    fn the_pointer_stays_on_a_display() {
        let two = monitors(&[(0, 0, 100, 100), (100, 50, 200, 150)]);
        assert_eq!(two.nearest(at(150, 100)), at(150, 100));
        assert_eq!(two.nearest(at(150, 45)), at(150, 50));
        assert_eq!(two.nearest(at(-9, 200)), at(0, 99));
    }

    #[test]
    fn this_computer_has_displays_or_the_list_is_empty() {
        for monitor in Monitors::now().0 {
            assert!(monitor.right > monitor.left && monitor.bottom > monitor.top);
        }
    }
}
