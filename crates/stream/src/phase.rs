//! Finds out how long finished pictures wait for the display, and by how much the host should
//! capture later or earlier so that they wait less.

use crate::clock::Ns;
use std::time::Duration;

/// A picture this close to the deadline often misses it.
const MARGIN: Ns = 1_000_000;
/// Smaller gains drown in the noise of the network.
const WORTH: Ns = 700_000;
const MIN_PICTURES: usize = 50;
const MAX_PICTURES: usize = 300;
const STEPS: Ns = 24;

/// When pictures were ready since the last answer.
#[derive(Default)]
pub struct Phase {
    ready: Vec<Ns>,
    /// Pictures from before the host has heard of a shift say nothing new.
    ignore_until: Ns,
}

impl Phase {
    pub fn ready(&mut self, now: Ns) {
        if now >= self.ignore_until && self.ready.len() < MAX_PICTURES {
            self.ready.push(now);
        }
    }

    /// Call it often. `deadline` is any moment, past or future, at which the display takes a new
    /// picture, and `period` lies between two of them. Returns the shift to ask for, in
    /// nanoseconds. Later is positive.
    pub fn shift(&mut self, now: Ns, deadline: Ns, period: Ns) -> Option<i64> {
        let first = *self.ready.first()?;
        let is_long_enough = now.saturating_sub(first) >= 1_000_000_000;
        if !is_long_enough || !(2_000_000..=50_000_000).contains(&period) {
            return None;
        }
        let ready = std::mem::take(&mut self.ready);
        if ready.len() < MIN_PICTURES {
            return None;
        }
        let shift = best(&ready, deadline, period)?;
        self.ignore_until = now + Duration::from_millis(150).as_nanos() as Ns;
        Some(shift)
    }
}

fn best(ready: &[Ns], deadline: Ns, period: Ns) -> Option<i64> {
    let mean_wait = |shift: Ns| {
        let wait = |&at: &Ns| {
            let left = i128::from(deadline) - i128::from(at + shift + MARGIN);
            left.rem_euclid(i128::from(period)) as Ns
        };
        ready.iter().map(wait).sum::<Ns>() / ready.len() as Ns
    };
    let (wait, shift) = (0..STEPS)
        .map(|step| period * step / STEPS)
        .map(|shift| (mean_wait(shift), shift))
        .min()?;
    if wait + WORTH >= mean_wait(0) {
        return None;
    }
    // The shorter way around.
    let shift = shift as i64;
    let period = period as i64;
    Some(if shift > period / 2 {
        shift - period
    } else {
        shift
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: Ns = 8_333_333;
    const DEADLINE: Ns = 70_000_000_123;

    /// Pictures that are ready `wait` before a deadline, give or take `spread`.
    fn pictures(phase: &mut Phase, wait: Ns, spread: Ns) -> Ns {
        let mut at = 0;
        for i in 0..150 {
            let wobble = (i * 7_919) % (spread + 1);
            at = DEADLINE + i * PERIOD - wait + wobble;
            phase.ready(at);
        }
        at
    }

    #[test]
    fn pictures_that_just_miss_the_display_come_closer_to_it() {
        // Ready 7 ms too early: capturing about 6 ms later is the same as 2.3 ms earlier.
        let mut phase = Phase::default();
        let now = pictures(&mut phase, 7_000_000, 0);
        let shift = phase.shift(now, DEADLINE, PERIOD).unwrap();
        let wait = (7_000_000 - shift).rem_euclid(PERIOD as i64) as Ns;
        assert!((MARGIN..MARGIN + 400_000).contains(&wait), "{wait}");
        // What was on its way does not count.
        phase.ready(now + 1);
        assert!(phase.ready.is_empty());
    }

    #[test]
    fn it_leaves_alone_what_is_good_or_has_no_rhythm() {
        let mut phase = Phase::default();
        let now = pictures(&mut phase, 1_500_000, 300_000);
        assert_eq!(phase.shift(now, DEADLINE, PERIOD), None);
        // Another frame rate than the display's meets it at every phase.
        let mut now = DEADLINE;
        for _ in 0..200 {
            now += PERIOD * 10 / 13;
            phase.ready(now);
        }
        assert_eq!(phase.shift(now, DEADLINE, PERIOD), None);
    }

    #[test]
    fn it_wants_a_second_of_pictures() {
        let mut phase = Phase::default();
        for i in 0..60 {
            phase.ready(DEADLINE + i * PERIOD);
            assert_eq!(
                phase.shift(DEADLINE + i * PERIOD, DEADLINE, PERIOD),
                None,
                "{i}"
            );
        }
    }
}
