//! Decides how much to send: the bitrate, and how much of it repairs losses.
//!
//! The bitrate falls when packets start to wait in network queues, which happens before any are
//! lost. Random loss, as on Wi-Fi, does not: error correction handles that. Heavy loss could be
//! either, so the bitrate is lowered once, and restored if that did not help.

use proto::wire::Report;
use std::time::{Duration, Instant};

/// How often the reports are evaluated.
const WINDOW: Duration = Duration::from_millis(75);
/// More waiting than this means the network is full.
const QUEUE_LIMIT_US: u32 = 12_000;
/// For at least this long, because a single burst or a busy moment on Wi-Fi is not a trend.
const QUEUE_TIME: Duration = Duration::from_millis(50);
/// Loss above this may be congestion, whatever the queue looks like.
const LOSS_LIMIT: f64 = 0.10;
/// Time for a lower bitrate to take effect before judging it.
const SETTLE: Duration = Duration::from_millis(400);
/// Quiet time before trying more again.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long the bitrate that failed last counts as the limit.
const MEMORY: Duration = Duration::from_secs(30);
const MIN_BPS: f64 = 3e6;
/// Parity when nothing gets lost: enough for a stray packet per frame.
const MIN_PARITY: f64 = 5.0;
const MAX_PARITY: f64 = 60.0;

pub struct Rate {
    /// Most that the encoder may produce.
    max: f64,
    /// Everything that goes on the wire: video and parity.
    budget: f64,
    /// Smoothed share of packets lost, 0 to 1. Rises at once and falls slowly.
    loss: f64,
    window_start: Instant,
    at_start: Report,
    /// Since when packets wait too long.
    queued_since: Option<Instant>,
    lowered: Option<Instant>,
    /// Loss over the last few windows, since one window holds too few packets to judge.
    recent_loss: f64,
    /// Loss above this counts as congestion.
    loss_limit: f64,
    /// The loss and the budget before heavy loss lowered the bitrate.
    trial: Option<(f64, f64)>,
    /// What failed, and when.
    ceiling: Option<(f64, Instant)>,
}

impl Rate {
    pub fn new(max_bps: u64, now: Instant) -> Self {
        let max = (max_bps as f64).max(MIN_BPS);
        Self {
            max,
            budget: max * (1.0 + MIN_PARITY / 100.0),
            loss: 0.0,
            window_start: now,
            at_start: Report::default(),
            queued_since: None,
            lowered: None,
            recent_loss: 0.0,
            loss_limit: LOSS_LIMIT,
            trial: None,
            ceiling: None,
        }
    }

    pub fn set_max(&mut self, max_bps: u64) {
        self.max = (max_bps as f64).max(MIN_BPS);
        self.budget = self.budget.min(self.full_budget());
    }

    fn full_budget(&self) -> f64 {
        self.max * self.overhead()
    }

    /// Wire bits per video bit.
    fn overhead(&self) -> f64 {
        1.0 + f64::from(self.parity_percent()) / 100.0
    }

    /// What the encoder should produce. Parity comes on top.
    pub fn bitrate(&self) -> u64 {
        (self.budget / self.overhead()).min(self.max).round() as u64
    }

    pub fn loss(&self) -> f64 {
        self.loss
    }

    pub fn parity_percent(&self) -> u32 {
        // Losses cluster, so allow for several times the average.
        (MIN_PARITY + self.loss * 100.0 * 6.0).min(MAX_PARITY) as u32
    }

    pub fn report(&mut self, report: &Report, now: Instant) {
        if report.queue_us <= QUEUE_LIMIT_US {
            self.queued_since = None;
        } else if self.queued_since.is_none() {
            self.queued_since = Some(now);
        }
        let queued = self.queued_since.is_some_and(|at| now - at >= QUEUE_TIME);
        let elapsed = now - self.window_start;
        // Totals only grow, so anything else is a report that was overtaken.
        let due = elapsed >= WINDOW || (queued && self.settled(now) && !elapsed.is_zero());
        if !due || report.packets_expected < self.at_start.packets_expected {
            return;
        }
        let expected = report.packets_expected - self.at_start.packets_expected;
        let received = report
            .packets_received
            .saturating_sub(self.at_start.packets_received);
        let bytes = report
            .bytes_received
            .saturating_sub(self.at_start.bytes_received);
        // A handful of packets says nothing about a percentage.
        let loss = if expected >= 20 {
            1.0 - (received as f64 / expected as f64).min(1.0)
        } else {
            0.0
        };
        self.recent_loss += (loss - self.recent_loss) * 0.25;
        self.judge_trial(queued, now);
        let congested = queued || self.recent_loss > self.loss_limit;
        // A full network drops packets too, but there more parity would only make it worse.
        if !congested {
            self.loss = loss.max(self.loss + (loss - self.loss) * 0.015);
        }
        self.adjust(congested, bytes as f64 * 8.0 / elapsed.as_secs_f64(), now);
        self.window_start = now;
        self.at_start = *report;
    }

    /// Finds out whether sending less has reduced heavy loss.
    fn judge_trial(&mut self, queued: bool, now: Instant) {
        if self.recent_loss < LOSS_LIMIT / 2.0 {
            self.loss_limit = LOSS_LIMIT;
        }
        let Some((loss, budget)) = self.trial else {
            return;
        };
        if queued || !self.settled(now) {
            return;
        }
        self.trial = None;
        if self.recent_loss > loss * 0.6 {
            self.loss_limit = (self.recent_loss * 1.8).min(0.6);
            self.loss = self.recent_loss;
            self.budget = budget.min(self.full_budget());
            self.ceiling = None;
        }
    }

    fn settled(&self, now: Instant) -> bool {
        self.lowered.is_none_or(|at| now - at > SETTLE)
    }

    fn adjust(&mut self, congested: bool, delivered: f64, now: Instant) {
        if congested {
            if self.settled(now) {
                if self.queued_since.is_none() {
                    self.trial.get_or_insert((self.recent_loss, self.budget));
                } else {
                    self.trial = None;
                }
                self.ceiling = Some((self.budget, now));
                // Below what gets through, so that the queue drains. A quiet screen delivers
                // little without being limited, hence the lower bound.
                self.budget = (delivered * 0.75)
                    .clamp(self.budget * 0.3, self.budget * 0.85)
                    .max(MIN_BPS);
                self.lowered = Some(now);
            }
        } else if self.lowered.is_none_or(|at| now - at > PATIENCE) {
            let full = self.full_budget();
            self.budget = match self.ceiling {
                // Never limited, so extra parity need not cost picture quality.
                None => full,
                Some((failed, at)) if now - at < MEMORY && self.budget > failed * 0.8 => {
                    self.budget.min(full)
                }
                Some(_) => (self.budget * 1.015).min(full),
            };
        }
    }
}

/// Follows the wanted bitrate in few steps, because each one costs a keyframe.
pub struct Steps {
    current: u64,
    changed: Instant,
}

impl Steps {
    const RAISE_INTERVAL: Duration = Duration::from_secs(2);

    pub fn new(current: u64, now: Instant) -> Self {
        Self {
            current,
            changed: now,
        }
    }

    /// Returns the new bitrate if it is time to switch. Down happens at once, up when it is worth
    /// it.
    pub fn follow(&mut self, wanted: u64, max: u64, now: Instant) -> Option<u64> {
        let lower = wanted < self.current / 10 * 9;
        let higher = now - self.changed > Self::RAISE_INTERVAL
            && (wanted > self.current / 4 * 5 || (wanted == max && self.current < max));
        if !lower && !higher {
            return None;
        }
        self.current = wanted;
        self.changed = now;
        Some(wanted)
    }

    pub fn current(&self) -> u64 {
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link with a limited rate and one queue, fed 90 frames a second.
    struct Link {
        capacity: f64,
        random_loss: f64,
        /// Bits waiting.
        queue: f64,
        /// Bits that fit. More are lost.
        room: f64,
        owed_loss: f64,
        report: Report,
    }

    impl Link {
        fn new(mbps: f64, random_loss: f64) -> Self {
            Self {
                capacity: mbps * 1e6,
                random_loss,
                queue: 0.0,
                room: mbps * 1e6 * 0.15,
                owed_loss: 0.0,
                report: Report::default(),
            }
        }

        fn frame(&mut self, bits: f64) {
            let drained = self.queue.min(self.capacity / 90.0);
            self.queue -= drained;
            self.report.bytes_received += (drained / 8.0) as u64;
            let packets = (bits / 9600.0).ceil();
            let overflow = (self.queue + bits - self.room).max(0.0);
            self.queue += bits - overflow;
            self.owed_loss += packets * self.random_loss + overflow / 9600.0;
            let lost = self.owed_loss.floor().min(packets);
            self.owed_loss -= lost;
            self.report.packets_expected += packets as u64;
            self.report.packets_received += (packets - lost) as u64;
            self.report.queue_us = (self.queue / self.capacity * 1e6) as u32;
        }

        /// The same connection on a different network. Its totals go on.
        fn becomes(&mut self, other: Link) {
            *self = Link {
                report: self.report,
                ..other
            };
        }

        fn queue_ms(&self) -> f64 {
            self.queue / self.capacity * 1e3
        }
    }

    /// Runs for some seconds and calls `each` after every frame.
    fn run(
        link: &mut Link,
        rate: &mut Rate,
        now: &mut Instant,
        seconds: u32,
        mut each: impl FnMut(&Link, &Rate),
    ) {
        for _ in 0..seconds * 90 {
            let parity = 1.0 + f64::from(rate.parity_percent()) / 100.0;
            link.frame(rate.bitrate() as f64 / 90.0 * parity);
            *now += Duration::from_nanos(11_111_111);
            rate.report(&link.report, *now);
            each(link, rate);
        }
    }

    #[test]
    fn a_good_link_gets_the_full_bitrate_and_little_parity() {
        let mut now = Instant::now();
        let mut rate = Rate::new(47_000_000, now);
        run(
            &mut Link::new(500.0, 0.0),
            &mut rate,
            &mut now,
            20,
            |_, _| {},
        );
        assert_eq!(rate.bitrate(), 47_000_000);
        assert_eq!(rate.parity_percent(), 5);
    }

    #[test]
    fn random_loss_raises_parity_and_not_the_bitrate_down() {
        let mut now = Instant::now();
        let mut rate = Rate::new(47_000_000, now);
        let mut link = Link::new(500.0, 0.02);
        run(&mut link, &mut rate, &mut now, 20, |_, _| {});
        assert_eq!(rate.bitrate(), 47_000_000);
        assert!(
            (14..=40).contains(&rate.parity_percent()),
            "{}",
            rate.parity_percent()
        );
        // Afterwards parity goes back, within a minute.
        link.becomes(Link::new(500.0, 0.0));
        run(&mut link, &mut rate, &mut now, 60, |_, _| {});
        assert!(rate.parity_percent() <= 6, "{}", rate.parity_percent());
    }

    #[test]
    fn heavy_random_loss_does_not_starve_the_picture() {
        let mut now = Instant::now();
        let mut rate = Rate::new(47_000_000, now);
        let mut link = Link::new(500.0, 0.15);
        run(&mut link, &mut rate, &mut now, 20, |_, _| {});
        assert!(rate.bitrate() > 40_000_000, "{}", rate.bitrate());
        assert_eq!(rate.parity_percent(), MAX_PARITY as u32);
    }

    /// Some routers drop what is over a limit instead of letting it wait.
    #[test]
    fn loss_from_a_limit_without_a_queue_lowers_the_bitrate() {
        let mut now = Instant::now();
        let mut rate = Rate::new(47_000_000, now);
        let mut link = Link::new(20.0, 0.0);
        link.room = 20e6 / 90.0 * 1.2;
        run(&mut link, &mut rate, &mut now, 20, |_, _| {});
        assert!(
            (5_000_000..22_000_000).contains(&rate.bitrate()),
            "{}",
            rate.bitrate()
        );
    }

    /// The link drops to less than the bitrate. The queue must drain quickly, without loss, and
    /// most of the capacity must then be used.
    #[test]
    fn a_sudden_limit_is_met_before_packets_are_lost() {
        let mut now = Instant::now();
        let mut rate = Rate::new(47_000_000, now);
        let mut link = Link::new(500.0, 0.0);
        run(&mut link, &mut rate, &mut now, 5, |_, _| {});
        link.becomes(Link::new(25.0, 0.0));
        let (mut frames, mut worst) = (0, 0.0f64);
        let mut slow_frames = 0;
        run(&mut link, &mut rate, &mut now, 60, |link, _| {
            frames += 1;
            worst = worst.max(link.queue_ms());
            slow_frames += u32::from(frames > 90 && link.queue_ms() > 25.0);
        });
        println!(
            "worst {worst:.0} ms, {slow_frames} slow, {:.1} Mbit/s",
            rate.bitrate() as f64 / 1e6
        );
        assert_eq!(link.report.packets_expected, link.report.packets_received);
        assert!(worst < 140.0, "worst queue {worst:.0} ms");
        assert!(
            slow_frames < 90,
            "{slow_frames} slow frames after the first second"
        );
        let mbps = rate.bitrate() as f64 / 1e6;
        assert!((14.0..=25.0).contains(&mbps), "{mbps}");
    }

    #[test]
    fn the_bitrate_returns_when_the_link_recovers() {
        let mut now = Instant::now();
        let mut rate = Rate::new(47_000_000, now);
        let mut link = Link::new(10.0, 0.0);
        run(&mut link, &mut rate, &mut now, 10, |_, _| {});
        assert!(rate.bitrate() < 12_000_000);
        link.becomes(Link::new(500.0, 0.0));
        run(&mut link, &mut rate, &mut now, 60, |_, _| {});
        assert_eq!(rate.bitrate(), 47_000_000);
    }

    #[test]
    fn a_quiet_screen_is_not_congestion() {
        let mut now = Instant::now();
        let mut rate = Rate::new(47_000_000, now);
        for _ in 0..1000 {
            now += Duration::from_millis(25);
            rate.report(&Report::default(), now);
        }
        assert_eq!(rate.bitrate(), 47_000_000);
    }

    #[test]
    fn steps_are_few_going_up_and_immediate_going_down() {
        let start = Instant::now();
        let mut steps = Steps::new(40, start);
        assert_eq!(steps.follow(37, 40, start), None);
        assert_eq!(steps.follow(20, 40, start), Some(20));
        assert_eq!(steps.follow(30, 40, start), None);
        let later = start + Duration::from_secs(3);
        assert_eq!(steps.follow(22, 40, later), None);
        assert_eq!(steps.follow(30, 40, later), Some(30));
        assert_eq!(
            steps.follow(40, 40, later + Duration::from_secs(3)),
            Some(40)
        );
    }
}
