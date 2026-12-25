//! Collects the panel's numbers while it is open.

use crate::link::Totals;
use crate::panel::Numbers;
use crate::stats::Summary;
use crate::{Viewer, lock, percent_lost};
use media::clock::{self, Ns};
use std::collections::VecDeque;
use std::sync::Arc;

/// A freeze is over in an instant, so it stays in the panel for this many intervals.
const FREEZES: usize = 10;

pub struct Meter {
    viewer: Arc<Viewer>,
    before: Option<(Ns, Totals)>,
    freezes: VecDeque<f64>,
}

impl Meter {
    pub fn new(viewer: Arc<Viewer>) -> Self {
        Self {
            viewer,
            before: None,
            freezes: VecDeque::new(),
        }
    }

    /// Returns what happened since the last call, and goes on measuring if the panel is `open`.
    pub fn measure(&mut self, open: bool) -> Numbers {
        // Made before the lock is taken, because the render thread needs it for each frame.
        let next = open.then(Summary::new);
        let recent = lock(&self.viewer.stats).measure(next);
        let link = self.viewer.link().map(|link| link.totals());
        let now = (clock::now(), link.unwrap_or_default());
        let before = self.before.replace(now);
        if !open {
            self.before = None;
        }
        let (Some(recent), Some(before)) = (recent, before) else {
            self.freezes.clear();
            return Numbers::default();
        };
        if self.freezes.len() == FREEZES {
            self.freezes.pop_front();
        }
        self.freezes.push_back(recent.longest_freeze_ms);
        let longest = self.freezes.iter().copied().fold(0.0, f64::max);
        numbers(&recent, before, now, longest)
    }
}

fn numbers(recent: &Summary, before: (Ns, Totals), now: (Ns, Totals), freeze: f64) -> Numbers {
    let seconds = now.0.saturating_sub(before.0).max(1) as f64 / 1e9;
    // A new connection counts from zero again.
    let start = if now.1.received < before.1.received {
        Totals::default()
    } else {
        before.1
    };
    let received = now.1.received - start.received;
    let expected = now.1.expected.saturating_sub(start.expected);
    let bytes = now.1.bytes.saturating_sub(start.bytes);
    Numbers {
        delays: std::array::from_fn(|stage| recent.median(stage)),
        fps: Some(recent.presented as f64 / seconds),
        mbps: Some(bytes as f64 * 8.0 / seconds / 1e6),
        lost_percent: (expected > 0).then(|| percent_lost(received, expected)),
        longest_freeze_ms: Some(freeze),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Ns = 1_000_000_000;

    fn totals(received: u64, expected: u64, bytes: u64) -> Totals {
        Totals {
            received,
            expected,
            bytes,
        }
    }

    #[test]
    fn numbers_cover_only_the_interval() {
        let mut recent = Summary::new();
        recent.presented = 45;
        let before = (SECOND, totals(1000, 1000, 5_000_000));
        let now = (SECOND * 3 / 2, totals(1090, 1100, 6_000_000));
        let seen = numbers(&recent, before, now, 12.0);
        assert_eq!((seen.fps, seen.mbps), (Some(90.0), Some(16.0)));
        assert!((seen.lost_percent.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(seen.delays, [None; 5]);
    }

    #[test]
    fn a_new_connection_and_a_lost_one_make_sense() {
        let recent = Summary::new();
        let before = (0, totals(1000, 1000, 5_000_000));
        let seen = numbers(&recent, before, (SECOND, totals(10, 10, 1_000_000)), 0.0);
        assert_eq!((seen.mbps, seen.lost_percent), (Some(8.0), Some(0.0)));
        let seen = numbers(&recent, before, (SECOND, Totals::default()), 0.0);
        assert_eq!((seen.mbps, seen.lost_percent), (Some(0.0), None));
    }
}
