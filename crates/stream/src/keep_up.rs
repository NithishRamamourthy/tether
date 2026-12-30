//! Notices a decoder that cannot keep up, and finds the frame rate that it can.
//!
//! The host slows down for a bad network by itself. That the pictures arrive, but wait here for a
//! weak decoder, only we can see.

use std::time::{Duration, Instant};

/// Short enough to act before pictures are thrown away, and long enough for one burst to pass.
const WINDOW: Duration = Duration::from_millis(700);
/// So many pictures wait on average.
const BEHIND: f64 = 3.0;
/// The host forgets the limit unless it hears it again.
const REPEAT: Duration = Duration::from_millis(500);
/// How long all has to go well before more is tried. Doubles whenever that was too much.
const PATIENCE: Duration = Duration::from_secs(15);
const MAX_PATIENCE: Duration = Duration::from_secs(240);
const LOWEST: f64 = 10.0;
/// No display that we know needs more, so this is no limit.
const HIGHEST: f64 = 250.0;

pub struct KeepUp {
    since: Instant,
    /// Pictures, and the sum of how many waited, since then.
    arrived: u32,
    waited: usize,
    waiting_at_start: usize,
    limit: Option<f64>,
    changed: Instant,
    patience: Duration,
    told: Option<Instant>,
}

impl KeepUp {
    pub fn new(now: Instant) -> Self {
        Self {
            since: now,
            arrived: 0,
            waited: 0,
            waiting_at_start: 0,
            limit: None,
            changed: now,
            patience: PATIENCE,
            told: None,
        }
    }

    /// A picture has arrived while `waiting` others wait. Returns the frame rate to ask for, now
    /// and then for as long as there is a limit.
    pub fn arrived(&mut self, waiting: usize, now: Instant) -> Option<u8> {
        self.arrived += 1;
        self.waited += waiting;
        let elapsed = now - self.since;
        if elapsed >= WINDOW {
            // A quiet screen has long pauses, which say nothing about the decoder.
            if elapsed < WINDOW * 2 {
                self.judge(waiting, elapsed, now);
            }
            self.since = now;
            self.arrived = 0;
            self.waited = 0;
            self.waiting_at_start = waiting;
        }
        let limit = self.limit?;
        if self.told.is_some_and(|at| now - at < REPEAT) {
            return None;
        }
        self.told = Some(now);
        Some(limit as u8)
    }

    fn judge(&mut self, waiting: usize, elapsed: Duration, now: Instant) {
        let average = self.waited as f64 / f64::from(self.arrived);
        // More than waited before, so this is not just the rest of an old pile.
        if average >= BEHIND && waiting >= self.waiting_at_start {
            let decoded = f64::from(self.arrived) + self.waiting_at_start as f64 - waiting as f64;
            let limit = (decoded / elapsed.as_secs_f64() * 0.85).clamp(LOWEST, HIGHEST);
            if self.limit.is_some() {
                self.patience = (self.patience * 2).min(MAX_PATIENCE);
            }
            self.limit = Some(self.limit.map_or(limit, |old| old.min(limit)));
            self.changed = now;
            self.told = None;
        } else if let Some(limit) = self.limit
            && now - self.changed >= self.patience
        {
            self.limit = Some(limit * 1.3).filter(|&limit| limit < HIGHEST);
            self.changed = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a decoder that manages `able` pictures a second. Returns the frame rate in the end
    /// and the most pictures that waited in the last half.
    fn run(able: f64, seconds: f64) -> (f64, usize) {
        const FULL: f64 = 60.0;
        let start = Instant::now();
        let mut keep_up = KeepUp::new(start);
        let (mut at, mut rate, mut asked_at) = (0.0, FULL, 0.0);
        let (mut pile, mut worst) = (0.0f64, 0);
        while at < seconds {
            at += 1.0 / rate;
            pile = (pile - able / rate).max(0.0);
            let now = start + Duration::from_secs_f64(at);
            if let Some(limit) = keep_up.arrived(pile as usize, now) {
                rate = f64::from(limit).min(FULL);
                asked_at = at;
            } else if at - asked_at > 3.0 {
                rate = FULL;
            }
            pile += 1.0;
            if at > seconds / 2.0 {
                worst = worst.max(pile as usize);
            }
        }
        (rate, worst)
    }

    #[test]
    fn a_weak_decoder_gets_what_it_can_do() {
        let (rate, worst) = run(35.0, 600.0);
        assert!((22.0..=46.0).contains(&rate), "{rate}");
        assert!(
            worst < 30,
            "{worst} waited, so pictures would be thrown away"
        );
    }

    #[test]
    fn a_good_decoder_is_left_alone() {
        assert_eq!(run(70.0, 60.0), (60.0, 1));
    }

    #[test]
    fn a_burst_after_a_pause_is_no_weakness() {
        let start = Instant::now();
        let mut keep_up = KeepUp::new(start);
        for i in 0..600u32 {
            let waiting = if i % 60 < 8 { 8 - i as usize % 60 } else { 0 };
            let now = start + Duration::from_secs_f64(f64::from(i) / 60.0);
            assert_eq!(keep_up.arrived(waiting, now), None);
        }
    }
}
