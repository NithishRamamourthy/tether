//! Turns per-frame timestamps into latency statistics.

use media::FrameTimes;
use media::clock::Ns;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The run ended before the viewer decoded it.
    NotDecoded,
    /// Decoded, but a newer frame was presented instead.
    Superseded,
    Presented,
}

/// One encoded frame.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: u64,
    pub times: FrameTimes,
    pub bytes: usize,
    pub keyframe: bool,
    pub outcome: Outcome,
}

/// The measured period: `start` is included, `end` is not.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub start: Ns,
    pub end: Ns,
}

impl Window {
    pub fn contains(&self, time: Ns) -> bool {
        (self.start..self.end).contains(&time)
    }

    pub fn seconds(&self) -> f64 {
        self.end.saturating_sub(self.start) as f64 / 1e9
    }
}

/// Latencies in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Percentiles {
    pub p50: Ns,
    pub p95: Ns,
    pub p99: Ns,
    pub max: Ns,
}

impl Percentiles {
    /// `None` when there are no samples.
    pub fn of(mut samples: Vec<Ns>) -> Option<Self> {
        samples.sort_unstable();
        Some(Self {
            p50: nearest_rank(&samples, 50)?,
            p95: nearest_rank(&samples, 95)?,
            p99: nearest_rank(&samples, 99)?,
            max: *samples.last()?,
        })
    }
}

/// Nearest-rank percentile: the smallest sample that at least `percent`% of the samples do
/// not exceed. It is always a value that was measured, never an interpolation.
fn nearest_rank(sorted: &[Ns], percent: usize) -> Option<Ns> {
    let rank = (sorted.len() * percent).div_ceil(100);
    sorted.get(rank.max(1) - 1).copied()
}

pub struct Stage {
    pub name: &'static str,
    /// Frames that had both timestamps.
    pub samples: usize,
    pub latency: Option<Percentiles>,
}

pub struct Summary {
    /// In pipeline order, then the two totals.
    pub stages: Vec<Stage>,
    pub captured_to_presented: Option<Percentiles>,
    pub encoded: usize,
    pub decoded: usize,
    pub presented: usize,
    pub superseded: usize,
    pub not_decoded: usize,
    pub keyframes: usize,
    /// Stage times left out because the later timestamp was before the earlier one.
    pub backwards: usize,
    pub fps: f64,
    pub bitrate_mbps: f64,
    pub average_bytes: f64,
}

type Pick = fn(&FrameTimes) -> Ns;

/// Summarises the frames captured within `window`.
pub fn summarize(rows: &[Row], window: Window) -> Summary {
    let rows: Vec<&Row> = rows
        .iter()
        .filter(|r| window.contains(r.times.captured))
        .collect();
    let mut backwards = 0;
    let mut measure = |from: Pick, to: Pick| {
        let mut samples = Vec::with_capacity(rows.len());
        for row in &rows {
            let (start, end) = (from(&row.times), to(&row.times));
            if start == 0 || end == 0 {
                continue;
            }
            match end.checked_sub(start) {
                Some(latency) => samples.push(latency),
                None => backwards += 1,
            }
        }
        (samples.len(), Percentiles::of(samples))
    };

    let captured_to_presented: (&str, Pick, Pick) =
        ("captured -> presented", |t| t.captured, |t| t.presented);
    let stages: Vec<Stage> = [
        (
            "composed -> captured",
            (|t| t.composed) as Pick,
            (|t| t.captured) as Pick,
        ),
        ("captured -> encoded", |t| t.captured, |t| t.encoded),
        ("encoded -> decoded", |t| t.encoded, |t| t.decoded),
        ("decoded -> presented", |t| t.decoded, |t| t.presented),
        captured_to_presented,
        ("composed -> presented", |t| t.composed, |t| t.presented),
    ]
    .into_iter()
    .map(|(name, from, to)| {
        let (samples, latency) = measure(from, to);
        Stage {
            name,
            samples,
            latency,
        }
    })
    .collect();

    let count = |outcome| rows.iter().filter(|r| r.outcome == outcome).count();
    let presented = count(Outcome::Presented);
    let superseded = count(Outcome::Superseded);
    let bytes: usize = rows.iter().map(|r| r.bytes).sum();
    let per = |total: f64, by: f64| if by > 0.0 { total / by } else { 0.0 };
    Summary {
        captured_to_presented: stages
            .iter()
            .find(|s| s.name == captured_to_presented.0)
            .and_then(|s| s.latency),
        stages,
        encoded: rows.len(),
        decoded: presented + superseded,
        presented,
        superseded,
        not_decoded: count(Outcome::NotDecoded),
        keyframes: rows.iter().filter(|r| r.keyframe).count(),
        backwards,
        fps: per(presented as f64, window.seconds()),
        bitrate_mbps: per(bytes as f64 * 8.0 / 1e6, window.seconds()),
        average_bytes: per(bytes as f64, rows.len() as f64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Ns = 1_000_000;

    fn row(id: u64, captured: Ns) -> Row {
        Row {
            id,
            times: FrameTimes {
                composed: captured - MS,
                captured,
                encoded: captured + 2 * MS,
                decoded: captured + 5 * MS,
                presented: captured + 6 * MS,
            },
            bytes: 1000,
            keyframe: false,
            outcome: Outcome::Presented,
        }
    }

    fn latency(summary: &Summary, name: &str) -> Option<Ns> {
        let stage = summary.stages.iter().find(|s| s.name == name).unwrap();
        stage.latency.map(|l| l.p50)
    }

    #[test]
    fn percentiles_of_one_to_a_hundred() {
        let samples = (1..=100).rev().collect();
        assert_eq!(
            Percentiles::of(samples),
            Some(Percentiles {
                p50: 50,
                p95: 95,
                p99: 99,
                max: 100
            })
        );
    }

    #[test]
    fn percentiles_round_the_rank_up() {
        let p = Percentiles::of(vec![40, 10, 30, 20, 50]).unwrap();
        assert_eq!((p.p50, p.p95, p.p99, p.max), (30, 50, 50, 50));
        assert_eq!(Percentiles::of(vec![10, 20]).unwrap().p50, 10);
    }

    #[test]
    fn no_samples_and_one_sample() {
        assert_eq!(Percentiles::of(vec![]), None);
        let p = Percentiles::of(vec![7]).unwrap();
        assert_eq!((p.p50, p.p95, p.p99, p.max), (7, 7, 7, 7));
    }

    #[test]
    fn stages_and_rates() {
        let rows: Vec<Row> = (0..10).map(|n| row(n, (100 + n * 100) * MS)).collect();
        let window = Window {
            start: 100 * MS,
            end: 1100 * MS,
        };
        let s = summarize(&rows, window);
        assert_eq!(latency(&s, "composed -> captured"), Some(MS));
        assert_eq!(latency(&s, "captured -> encoded"), Some(2 * MS));
        assert_eq!(latency(&s, "encoded -> decoded"), Some(3 * MS));
        assert_eq!(latency(&s, "decoded -> presented"), Some(MS));
        assert_eq!(latency(&s, "captured -> presented"), Some(6 * MS));
        assert_eq!(latency(&s, "composed -> presented"), Some(7 * MS));
        assert_eq!(s.captured_to_presented.unwrap().max, 6 * MS);
        assert_eq!(s.fps, 10.0);
        assert_eq!(s.bitrate_mbps, 0.08);
        assert_eq!(s.average_bytes, 1000.0);
    }

    #[test]
    fn frames_outside_the_window_are_left_out() {
        let rows = [row(1, 99 * MS), row(2, 100 * MS), row(3, 200 * MS)];
        let window = Window {
            start: 100 * MS,
            end: 200 * MS,
        };
        assert_eq!(summarize(&rows, window).encoded, 1);
    }

    #[test]
    fn unset_and_backwards_times_are_not_samples() {
        let window = Window {
            start: 1,
            end: 1000 * MS,
        };
        let mut unset = row(1, 100 * MS);
        unset.times.composed = 0;
        unset.times.presented = 0;
        unset.outcome = Outcome::Superseded;
        let mut backwards = row(2, 200 * MS);
        backwards.times.composed = 201 * MS;
        let s = summarize(&[unset, backwards], window);
        assert_eq!(latency(&s, "composed -> captured"), None);
        assert_eq!(s.backwards, 1);
        assert_eq!(s.captured_to_presented.unwrap().max, 6 * MS);
        assert_eq!((s.decoded, s.presented, s.superseded), (2, 1, 1));
    }

    #[test]
    fn an_empty_run_has_no_numbers() {
        let s = summarize(&[], Window { start: 0, end: 0 });
        assert!(s.stages.iter().all(|s| s.latency.is_none()));
        assert_eq!((s.fps, s.bitrate_mbps, s.average_bytes), (0.0, 0.0, 0.0));
    }
}
