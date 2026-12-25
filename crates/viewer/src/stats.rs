//! Measures the stream from the viewer's side, with the host's times already converted.

use media::FrameTimes;
use media::clock::Ns;
use std::fmt::Write as _;
use std::path::Path;

/// Tenths of a millisecond, up to half a second.
const BUCKETS: usize = 5000;
/// Freezes this soon after the first picture do not count.
const START_UP: Ns = 1_000_000_000;

/// One frame that was decoded.
#[derive(Clone, Copy, Debug, Default)]
pub struct Row {
    pub id: u64,
    pub bytes: usize,
    pub keyframe: bool,
    /// Zero for `presented` if a newer frame was shown instead.
    pub times: FrameTimes,
    /// The last packet that was needed arrived.
    pub received: Ns,
}

/// Counts delays without storing each one, since a session can last for hours.
#[derive(Clone)]
struct Histogram {
    buckets: Vec<u32>,
    count: u64,
}

impl Histogram {
    fn new() -> Self {
        Self {
            buckets: vec![0; BUCKETS],
            count: 0,
        }
    }

    fn add(&mut self, from: Ns, to: Ns) {
        if from == 0 || to == 0 {
            return;
        }
        // Clocks are matched to within a fraction of a millisecond, so this can be negative.
        let bucket = (to.saturating_sub(from) / 100_000) as usize;
        self.buckets[bucket.min(BUCKETS - 1)] += 1;
        self.count += 1;
    }

    /// In milliseconds, by the nearest-rank method.
    fn percentile(&self, percent: u64) -> f64 {
        let rank = (self.count * percent).div_ceil(100).max(1);
        let mut seen = 0;
        let bucket = self.buckets.iter().position(|&n| {
            seen += u64::from(n);
            seen >= rank
        });
        bucket.unwrap_or(0) as f64 / 10.0
    }
}

pub const STAGES: [&str; 5] = [
    "captured -> encoded",
    "encoded -> received",
    "received -> decoded",
    "decoded -> presented",
    "captured -> presented",
];

#[derive(Clone)]
pub struct Summary {
    stages: [Histogram; 5],
    pub frames: u64,
    pub presented: u64,
    pub keyframes: u64,
    pub bytes: u64,
    /// Longest time that the picture stood still although the host's screen changed.
    pub longest_freeze_ms: f64,
    pub freezes_over_100_ms: u64,
}

impl Summary {
    pub(crate) fn new() -> Self {
        Self {
            stages: std::array::from_fn(|_| Histogram::new()),
            frames: 0,
            presented: 0,
            keyframes: 0,
            bytes: 0,
            longest_freeze_ms: 0.0,
            freezes_over_100_ms: 0,
        }
    }

    /// Median and 95th percentile from capture to display, in milliseconds.
    pub fn delay(&self) -> (f64, f64) {
        let total = &self.stages[4];
        (total.percentile(50), total.percentile(95))
    }

    /// Of one of the [`STAGES`], in milliseconds, or `None` if it was never measured.
    pub fn median(&self, stage: usize) -> Option<f64> {
        let stage = &self.stages[stage];
        (stage.count > 0).then(|| stage.percentile(50))
    }

    pub fn table(&self) -> String {
        let mut text = format!(
            "  {:<24}{:>8}{:>8}{:>8}\n",
            "Delay in ms", "p50", "p95", "p99"
        );
        for (name, stage) in STAGES.iter().zip(&self.stages) {
            let p = [50, 95, 99].map(|p| stage.percentile(p));
            let _ = writeln!(text, "  {name:<24}{:>8.1}{:>8.1}{:>8.1}", p[0], p[1], p[2]);
        }
        text
    }
}

pub struct Stats {
    pub total: Summary,
    /// Since the last [`Self::take_recent`].
    recent: Summary,
    /// Exists only while someone watches the panel.
    panel: Option<Summary>,
    last_presented: Option<(u64, FrameTimes)>,
    /// When the host composed the frame right after that one, if it arrived.
    next_composed: Option<Ns>,
    rows: Option<Vec<Row>>,
    /// When the first frame was shown; zero before that.
    pub first_presented: Ns,
}

impl Stats {
    pub fn new(keep_rows: bool) -> Self {
        Self {
            total: Summary::new(),
            recent: Summary::new(),
            panel: None,
            last_presented: None,
            next_composed: None,
            rows: keep_rows.then(Vec::new),
            first_presented: 0,
        }
    }

    pub fn add(&mut self, row: Row) {
        let t = row.times;
        for summary in [&mut self.total, &mut self.recent]
            .into_iter()
            .chain(&mut self.panel)
        {
            summary.frames += 1;
            summary.bytes += row.bytes as u64;
            summary.keyframes += u64::from(row.keyframe);
            let points = [
                (t.captured, t.encoded),
                (t.encoded, row.received),
                (row.received, t.decoded),
                (t.decoded, t.presented),
                (t.captured, t.presented),
            ];
            for (stage, (from, to)) in summary.stages.iter_mut().zip(points) {
                stage.add(from, to);
            }
        }
        if self.last_presented.is_some_and(|(id, _)| row.id == id + 1) {
            self.next_composed = Some(t.composed);
        }
        if t.presented != 0 {
            if self.first_presented == 0 {
                self.first_presented = t.presented;
            }
            self.shown(row.id, t);
        }
        if let Some(rows) = &mut self.rows {
            rows.push(row);
        }
    }

    fn shown(&mut self, id: u64, times: FrameTimes) {
        let next = self.next_composed.take();
        let freeze = match self.last_presented.replace((id, times)) {
            Some((_, last)) => {
                let shown = times.presented.saturating_sub(last.presented);
                // Until the next frame, the host's screen stood still. If that one was lost,
                // it is unknown when it was due.
                let still = next.map_or(0, |next| next.saturating_sub(last.composed));
                shown.saturating_sub(still)
            }
            None => 0,
        };
        // Setting up the decoder and the encoder is not a fault of the stream.
        let starting = times.presented - self.first_presented < START_UP;
        let freeze = if starting { 0 } else { freeze };
        let ms = freeze as f64 / 1e6;
        for summary in [&mut self.total, &mut self.recent]
            .into_iter()
            .chain(&mut self.panel)
        {
            summary.presented += 1;
            summary.longest_freeze_ms = summary.longest_freeze_ms.max(ms);
            summary.freezes_over_100_ms += u64::from(ms > 100.0);
        }
    }

    pub fn take_recent(&mut self) -> Summary {
        std::mem::replace(&mut self.recent, Summary::new())
    }

    /// Returns what the panel's summary has counted, and goes on with `next`. Without one,
    /// nothing is counted for the panel.
    pub(crate) fn measure(&mut self, next: Option<Summary>) -> Option<Summary> {
        std::mem::replace(&mut self.panel, next)
    }
}

/// Writes one line per frame. Times are nanoseconds on the viewer's clock.
pub fn write_csv(stats: &Stats, path: &Path) -> std::io::Result<()> {
    let mut text =
        String::from("id,composed,captured,encoded,received,decoded,presented,bytes,keyframe\n");
    for row in stats.rows.iter().flatten() {
        let t = row.times;
        let _ = writeln!(
            text,
            "{},{},{},{},{},{},{},{},{}",
            row.id,
            t.composed,
            t.captured,
            t.encoded,
            row.received,
            t.decoded,
            t.presented,
            row.bytes,
            u8::from(row.keyframe)
        );
    }
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Ns = 1_000_000;

    fn row(id: u64, composed: Ns, presented: Ns) -> Row {
        Row {
            id,
            times: FrameTimes {
                composed: composed * MS,
                captured: composed * MS,
                encoded: (composed + 7) * MS,
                decoded: (composed + 9) * MS,
                presented: presented * MS,
            },
            received: (composed + 8) * MS,
            ..Default::default()
        }
    }

    #[test]
    fn a_still_screen_is_no_freeze_but_a_late_frame_is() {
        let mut stats = Stats::new(false);
        stats.add(row(0, 1, 13));
        stats.add(row(1, 1500, 1512));
        stats.add(row(2, 3000, 3012));
        assert_eq!(stats.total.longest_freeze_ms, 0.0);
        stats.add(row(3, 3011, 3053));
        assert_eq!(stats.total.longest_freeze_ms, 30.0);
        // Frames 4 to 12 never arrived.
        stats.add(row(13, 3160, 3173));
        assert_eq!(stats.total.longest_freeze_ms, 120.0);
        assert_eq!(stats.total.freezes_over_100_ms, 1);
        // After a still second, two frames arrive together, and only the newer one is shown.
        stats.add(row(14, 4160, 0));
        stats.add(row(15, 4171, 4183));
        assert_eq!(stats.total.longest_freeze_ms, 120.0);
    }

    #[test]
    fn percentiles_and_intervals() {
        let mut stats = Stats::new(true);
        for id in 1..=100 {
            stats.add(row(id, 1000 + id * 11, 1000 + id * 11 + id));
        }
        assert_eq!(stats.total.delay(), (50.0, 95.0));
        assert_eq!(stats.take_recent().frames, 100);
        assert_eq!(stats.take_recent().frames, 0);
        assert_eq!(stats.rows.as_ref().unwrap().len(), 100);
    }

    #[test]
    fn the_panel_counts_on_its_own_while_open() {
        let mut stats = Stats::new(false);
        stats.add(row(1, 1000, 1012));
        assert!(stats.measure(Some(Summary::new())).is_none());
        stats.add(row(2, 1011, 1024));
        stats.take_recent();
        stats.add(row(3, 1022, 1035));
        let panel = stats.measure(None).unwrap();
        assert_eq!((panel.frames, panel.presented), (2, 2));
        assert_eq!((panel.median(0), panel.median(4)), (Some(7.0), Some(13.0)));
        assert_eq!(Summary::new().median(4), None);
        stats.add(row(4, 1033, 1046));
        assert!(stats.measure(None).is_none());
        assert_eq!(stats.total.frames, 4);
    }

    #[test]
    fn unknown_times_are_not_counted() {
        let mut stats = Stats::new(false);
        stats.add(Row {
            id: 1,
            ..Default::default()
        });
        assert_eq!((stats.total.frames, stats.total.presented), (1, 0));
        assert_eq!(stats.total.delay(), (0.0, 0.0));
    }
}
