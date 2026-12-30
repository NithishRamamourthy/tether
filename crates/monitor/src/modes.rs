//! Which sizes and rates the virtual displays offer, and what to use when one is missing.

use crate::{Mode, MonitorError};

/// Every size gets all of these from the driver.
pub const RATES: [u32; 7] = [60, 90, 120, 144, 165, 240, 280];

/// The driver reads its list only when it starts. So it has the screens that people own from the
/// beginning, and a new device seldom has to do with a smaller one.
pub const SIZES: [(u32, u32); 26] = [
    // Monitors, laptops and TVs.
    (1280, 720),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (1920, 1200),
    (2256, 1504),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (2880, 1800),
    (3000, 2000),
    (3440, 1440),
    (3840, 2160),
    // Phones.
    (1600, 720),
    (2340, 1080),
    (2400, 1080),
    (2424, 1080),
    (2992, 1344),
    (3088, 1440),
    (3120, 1440),
    (3200, 1440),
    // Tablets.
    (1340, 800),
    (2000, 1200),
    (2304, 1440),
    (2800, 1752),
    (2960, 1848),
];

/// 1366x768 counts as 16 to 9, and so do the odd sizes of phones for their neighbours.
fn same_shape(a: Mode, b: Mode) -> bool {
    let (a, b) = (
        u64::from(a.width) * u64::from(b.height),
        u64::from(b.width) * u64::from(a.height),
    );
    a.abs_diff(b) * 100 <= a.max(b)
}

/// The best of the `offered` modes for a viewer that wants another one: the largest that is not
/// larger and has the same shape. Otherwise its picture gets borders, or is scaled down.
pub fn nearest(wanted: Mode, offered: &[Mode]) -> Option<Mode> {
    let area = |mode: &Mode| u64::from(mode.width) * u64::from(mode.height);
    let fits = |mode: &&Mode| mode.width <= wanted.width && mode.height <= wanted.height;
    let shaped = |mode: &&Mode| same_shape(**mode, wanted);
    let size = offered
        .iter()
        .filter(fits)
        .filter(shaped)
        .max_by_key(|m| area(m))
        .or_else(|| offered.iter().filter(fits).max_by_key(|m| area(m)))
        .or_else(|| offered.iter().filter(shaped).min_by_key(|m| area(m)))?;
    let rates = || {
        offered
            .iter()
            .filter(|m| (m.width, m.height) == (size.width, size.height))
    };
    // Frames beyond the viewer's rate would be wasted. 59.94 Hz is called 59 or 60.
    rates()
        .filter(|m| m.hz <= wanted.hz + 1)
        .max_by_key(|m| m.hz)
        .or_else(|| rates().min_by_key(|m| m.hz))
        .copied()
}

/// The same with an error that says what was missing.
pub(crate) fn choose(wanted: Mode, offered: &[Mode]) -> Result<Mode, MonitorError> {
    nearest(wanted, offered).ok_or(MonitorError::NoSuchMode(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode::new(width, height, hz).unwrap()
    }

    #[test]
    fn what_is_there_is_used_as_it_is() {
        let offered = [mode(1920, 1080, 60), mode(1920, 1080, 144)];
        for wanted in offered {
            assert_eq!(nearest(wanted, &offered), Some(wanted));
        }
    }

    #[test]
    fn a_smaller_one_of_the_same_shape_comes_first() {
        let offered = [
            mode(1920, 1080, 60),
            mode(1920, 1200, 60),
            mode(1920, 1200, 90),
            mode(1920, 1200, 144),
            mode(2560, 1440, 90),
            mode(3840, 2400, 90),
        ];
        let best = |w, h, hz| nearest(mode(w, h, hz), &offered);
        assert_eq!(best(2880, 1800, 90), Some(offered[2]));
        assert_eq!(best(2880, 1800, 120), Some(offered[2]));
        // Too fast is better than nothing.
        assert_eq!(best(2880, 1800, 30), Some(offered[1]));
        assert_eq!(best(2732, 1536, 60), Some(offered[4]));
    }

    #[test]
    fn without_the_shape_the_size_still_counts() {
        let offered = [mode(1920, 1080, 60), mode(2560, 1440, 60)];
        assert_eq!(nearest(mode(2000, 1500, 60), &offered), Some(offered[0]));
        assert_eq!(nearest(mode(1280, 720, 60), &offered), Some(offered[0]));
        assert_eq!(nearest(mode(800, 1200, 60), &offered), None);
        assert_eq!(nearest(mode(1280, 720, 60), &[]), None);
    }

    #[test]
    fn the_list_is_valid_and_has_no_doubles() {
        for (index, size) in SIZES.iter().enumerate() {
            assert!(Mode::new(size.0, size.1, RATES[0]).is_some());
            assert!(!SIZES[..index].contains(size), "{size:?}");
        }
    }
}
