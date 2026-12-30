//! Holds just enough sound to cover uneven arrival.
//!
//! The two sound cards' clocks never agree, so without correction the buffer would slowly fill
//! up or run dry. Playing up to 0.5% faster or slower keeps it at the wanted level, and nobody
//! can hear that.

use crate::{SAMPLE_RATE, Sample};
use std::collections::VecDeque;

const MS: f64 = SAMPLE_RATE as f64 / 1000.0;
/// Kept on top of the largest dip seen lately.
const SAFETY: f64 = 3.0 * MS;
const FIRST_DIP: f64 = 5.0 * MS;
const MAX_DIP: f64 = 80.0 * MS;
/// Time in which the memory of a dip halves. Long, because the two clocks drift past each other
/// so slowly that the worst case comes back only every minute or so.
const DIP_HALF_LIFE: f64 = 300_000.0 * MS;
const AVERAGE_TIME: f64 = 1000.0 * MS;
const MAX_CORRECTION: f64 = 0.005;
/// With this much too much, skip ahead instead of playing faster.
const MAX_EXCESS: f64 = 30.0 * MS;
/// Starting and stopping takes this long, to avoid a click.
const FADE: f32 = 1.0 / (2.0 * MS as f32);

/// How much sound waits on top of what the network needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Buffer {
    /// For playing and for talking. The usual one.
    #[default]
    LowDelay,
    Balanced,
    /// For music over a bad network.
    Steady,
}

impl Buffer {
    fn extra(self) -> f64 {
        MS * match self {
            Self::LowDelay => 0.0,
            Self::Balanced => 40.0,
            Self::Steady => 150.0,
        }
    }
}

pub struct Jitter {
    /// May change while sound plays.
    pub buffer: Buffer,
    /// The first three are for interpolation: they are at or before the current position.
    samples: VecDeque<Sample>,
    /// Between the second and the third sample.
    fraction: f64,
    playing: bool,
    /// It ran dry, and nothing has arrived since.
    ran_dry: bool,
    gain: f32,
    last: Sample,
    /// Average level after a pull.
    average: f64,
    /// How far below the average the level has dipped.
    dip: f64,
    /// Times that sound arrived too late.
    pub gaps: u64,
}

impl Default for Jitter {
    fn default() -> Self {
        Self {
            buffer: Buffer::default(),
            samples: VecDeque::new(),
            fraction: 0.0,
            playing: false,
            ran_dry: false,
            gain: 0.0,
            last: [0.0; 2],
            average: 0.0,
            dip: FIRST_DIP,
            gaps: 0,
        }
    }
}

impl Jitter {
    pub fn push(&mut self, samples: impl IntoIterator<Item = Sample>) {
        self.samples.extend(samples);
    }

    /// Whether sound has stopped. Says so only once each time.
    pub fn take_ran_dry(&mut self) -> bool {
        std::mem::take(&mut self.ran_dry)
    }

    /// Call when sound resumes that should have arrived without a break.
    pub fn was_late(&mut self) {
        self.gaps += 1;
        self.dip = (self.dip + 10.0 * MS).min(MAX_DIP);
    }

    /// How much sound waits, in milliseconds.
    pub fn level_ms(&self) -> f64 {
        self.samples.len() as f64 / MS
    }

    fn wanted(&self) -> f64 {
        self.dip + SAFETY + self.buffer.extra()
    }

    /// Fills `out` with the next moments, or with silence if there are none.
    pub fn pull(&mut self, out: &mut [Sample]) {
        let len = out.len() as f64;
        if !self.playing {
            if (self.samples.len() as f64) < self.wanted() + len {
                return self.fade_out(out);
            }
            self.playing = true;
            self.gain = 0.0;
            self.skip_to(self.wanted() + len);
            self.average = self.wanted();
        }
        let error = self.average - self.wanted();
        let ratio = 1.0 + (error / AVERAGE_TIME).clamp(-MAX_CORRECTION, MAX_CORRECTION);
        for (i, sample) in out.iter_mut().enumerate() {
            let [Some(&a), Some(&b), Some(&c), Some(&d)] =
                [0, 1, 2, 3].map(|i| self.samples.get(i))
            else {
                self.playing = false;
                self.ran_dry = true;
                return self.fade_out(&mut out[i..]);
            };
            self.gain = (self.gain + FADE).min(1.0);
            let t = self.fraction as f32;
            *sample = std::array::from_fn(|k| cubic(a[k], b[k], c[k], d[k], t) * self.gain);
            self.last = *sample;
            self.fraction += ratio;
            while self.fraction >= 1.0 {
                self.fraction -= 1.0;
                self.samples.pop_front();
            }
        }
        let level = self.samples.len() as f64;
        self.average += (level - self.average) * (len / AVERAGE_TIME).min(1.0);
        self.dip *= 0.5f64.powf(len / DIP_HALF_LIFE);
        self.dip = self.dip.max(self.average - level).min(MAX_DIP);
        if self.average > self.wanted() + MAX_EXCESS {
            self.skip_to(self.wanted());
            self.average = self.wanted();
            self.gain = 0.0;
        }
    }

    /// Drops the oldest sound.
    fn skip_to(&mut self, level: f64) {
        let excess = self.samples.len().saturating_sub(level as usize);
        self.samples.drain(..excess);
    }

    fn fade_out(&mut self, out: &mut [Sample]) {
        for sample in out {
            for value in &mut self.last {
                *value *= 1.0 - FADE * 4.0;
                if value.abs() < 1e-5 {
                    *value = 0.0;
                }
            }
            *sample = self.last;
        }
    }
}

/// A smooth curve through `b` and `c`, at `t` between them (Catmull-Rom).
fn cubic(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let x = c - a;
    let y = 2.0 * a - 5.0 * b + 4.0 * c - d;
    let z = 3.0 * (b - c) + d - a;
    b + 0.5 * t * (x + t * (y + t * z))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends 5 ms slices with a skewed clock and uneven delays, and plays 10 ms at a time.
    /// The left channel carries the time in seconds at which the sound was made. Returns the
    /// largest delay between network and speaker after ten seconds, in ms, and the gaps.
    fn simulate(minutes: u32, skew: f64, delay: impl Fn(u32) -> f64) -> (f64, u64) {
        let mut jitter = Jitter::default();
        let (mut sent, mut arrives, mut worst) = (0u32, 0.0f64, 0.0f64);
        let mut out = [[0.0; 2]; 480];
        for step in 0..minutes * 6000 {
            let now = f64::from(step) * 10.0;
            loop {
                let made = f64::from(sent + 1) * 5.0 * (1.0 + skew);
                // Packets do not overtake each other here.
                arrives = arrives.max(made + delay(sent));
                if arrives > now {
                    break;
                }
                if jitter.take_ran_dry() {
                    jitter.was_late();
                }
                // Keep the numbers small, because an f32 has only seven digits.
                let start = f64::from(sent) * 240.0;
                jitter.push((0..240).map(|i| [((start + f64::from(i)) % 48000.0) as f32, 0.0]));
                sent += 1;
            }
            jitter.pull(&mut out);
            // Skip the moment where the numbers wrap, since a curve through that means nothing.
            let step = out[479][0] - out[475][0];
            if now > 10_000.0 && jitter.gain == 1.0 && (3.9..4.1).contains(&step) {
                let made = f64::from(out[479][0]) / MS / 1000.0;
                let nominal = (now / 1000.0 / (1.0 + skew)) % 1.0;
                worst = worst.max((nominal - made).rem_euclid(1.0) * 1000.0);
            }
        }
        (worst, jitter.gaps)
    }

    /// Repeatable, uneven values from 0 to 1.
    fn noise(n: u32) -> f64 {
        f64::from(n.wrapping_mul(2_654_435_761) >> 12 & 0xFFFF) / 65536.0
    }

    #[test]
    fn a_larger_buffer_covers_longer_gaps() {
        let gaps = |buffer| {
            let mut jitter = Jitter {
                buffer,
                ..Default::default()
            };
            let mut out = [[0.0; 2]; 480];
            let mut silent = 0;
            for step in 0..600u32 {
                // Every second, nothing comes for 100 ms, and then all of it at once.
                let slices = match step % 100 {
                    90..=98 => 0,
                    99 => 10,
                    _ => 1,
                };
                jitter.push(std::iter::repeat_n([0.5; 2], slices * 480));
                jitter.pull(&mut out);
                silent += u32::from(step > 100 && out[479][0] < 0.1);
            }
            silent
        };
        assert_eq!(gaps(Buffer::Steady), 0);
        assert!(gaps(Buffer::LowDelay) > 0);
    }

    #[test]
    fn half_an_hour_of_drift_stays_under_50_ms() {
        for skew in [150e-6, -150e-6] {
            let (worst, gaps) = simulate(30, skew, |n| noise(n) * 4.0);
            println!("{worst:.1} ms, {gaps} gaps");
            assert!(worst < 30.0, "{worst} ms at {skew}");
            assert_eq!(gaps, 0, "at {skew}");
        }
    }

    #[test]
    fn a_wireless_network_costs_some_delay_but_few_gaps() {
        // Uneven by 8 ms, and now and then a stall of 25 ms.
        let delay = |n| noise(n) * 8.0 + if n % 3000 == 2999 { 25.0 } else { 0.0 };
        let (worst, gaps) = simulate(30, 1e-4, delay);
        println!("{worst:.1} ms, {gaps} gaps");
        assert!(worst < 80.0, "{worst}");
        assert!(gaps < 15, "{gaps}");
    }

    #[test]
    fn a_backlog_is_skipped_and_an_end_fades() {
        let mut jitter = Jitter::default();
        jitter.push(std::iter::repeat_n([0.5; 2], 48_000));
        let mut out = [[0.0; 2]; 480];
        jitter.pull(&mut out);
        assert!(jitter.level_ms() < 10.0, "{}", jitter.level_ms());
        assert!(out[0][0] < 0.02 && out[479][0] == 0.5);
        for _ in 0..10 {
            jitter.pull(&mut out);
        }
        assert!(jitter.take_ran_dry() && !jitter.take_ran_dry());
        assert_eq!(out, [[0.0; 2]; 480]);
        // No step may be large enough to click.
        jitter.push(std::iter::repeat_n([0.5; 2], 1_000));
        let mut all = Vec::new();
        for _ in 0..4 {
            jitter.pull(&mut out);
            all.extend(out);
        }
        let step = all.windows(2).map(|w| (w[0][0] - w[1][0]).abs());
        assert!(step.fold(0.0, f32::max) < 0.03);
    }

    #[test]
    fn interpolation_keeps_a_tone_clean() {
        let tone = |n: f64| (n * 3000.0 * std::f64::consts::TAU / 48_000.0).sin() as f32;
        let at = |n: i32| tone(f64::from(n));
        for step in 0..100 {
            let t = f64::from(step) / 100.0;
            let value = cubic(at(6), at(7), at(8), at(9), t as f32);
            assert!((value - tone(7.0 + t)).abs() < 0.005);
        }
    }
}
