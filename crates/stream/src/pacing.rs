//! When the next picture may be made.

use crate::clock::Ns;
use std::time::{Duration, Instant};

/// How far the encoder may overshoot before frames are skipped.
const MAX_DEBT: Duration = Duration::from_millis(50);

/// Spaces captures when the wanted rate is below the refresh rate.
pub struct Pacer {
    period: Ns,
    due: Ns,
}

impl Pacer {
    pub fn new(fps: u32) -> Self {
        Self {
            period: 1_000_000_000 / Ns::from(fps.max(1)),
            due: 0,
        }
    }

    /// Moves all captures from now on, so that they suit the viewer's display.
    pub fn shift(&mut self, by: i32) {
        self.due = self.due.saturating_add_signed(by.into());
    }

    pub fn wait(&self, now: Ns) -> Duration {
        Duration::from_nanos(self.due.saturating_sub(now))
    }

    /// Keeps the average rate, but does not make up for time lost while the screen was still.
    pub fn captured(&mut self, now: Ns) {
        let next = self.due + self.period;
        self.due = if next < now { now + self.period } else { next };
    }
}

/// Bits sent ahead of the bitrate. Encoders overshoot, and a keyframe always does.
#[derive(Default)]
pub struct Debt {
    bits: f64,
    at: Option<Instant>,
}

impl Debt {
    pub fn add(&mut self, bits: u64) {
        self.bits += bits as f64;
    }

    /// How long to pause so that the debt is acceptable again.
    pub fn excess(&mut self, bps: u64, now: Instant) -> Duration {
        // Encoders miss their target by a tenth or so without harm.
        let bps = bps as f64 * 1.25;
        if let Some(at) = self.at.replace(now) {
            self.bits = (self.bits - (now - at).as_secs_f64() * bps).max(0.0);
        }
        Duration::from_secs_f64(self.bits / bps.max(1.0)).saturating_sub(MAX_DEBT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debt_allows_a_keyframe_but_not_a_lasting_excess() {
        let (mut debt, mut now) = (Debt::default(), Instant::now());
        debt.excess(10_000_000, now);
        debt.add(500_000); // 40 ms at 12.5 Mbit/s
        assert_eq!(debt.excess(10_000_000, now), Duration::ZERO);
        let mut paused = Duration::ZERO;
        for _ in 0..90 {
            debt.add(222_222); // 20 Mbit/s at 90 fps
            let pause = debt.excess(10_000_000, now);
            paused += pause;
            now += pause + Duration::from_nanos(11_111_111);
        }
        assert!(paused > Duration::from_millis(500), "{paused:?}");
    }

    #[test]
    fn the_pacer_keeps_the_average_and_does_not_catch_up() {
        let mut pacer = Pacer::new(100);
        pacer.captured(1_000_000_000);
        assert_eq!(pacer.due, 1_010_000_000);
        pacer.captured(1_012_000_000);
        assert_eq!(pacer.due, 1_020_000_000);
        pacer.captured(5_000_000_000);
        assert_eq!(pacer.due, 5_010_000_000);
        pacer.shift(-3_000_000);
        pacer.captured(5_007_100_000);
        assert_eq!(pacer.due, 5_017_000_000);
    }
}
