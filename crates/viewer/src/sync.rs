//! Relates the host's clock to ours, and notices when packets start to queue up.

use media::clock::Ns;
use proto::wire::Status;
use std::time::Duration;

/// The best values of the last one to two periods count, so that clock drift and a changed route
/// are followed.
const PERIOD: Ns = 10_000_000_000;

/// The smallest value seen lately.
#[derive(Default)]
struct Lowest {
    started: Ns,
    current: Option<(i64, i64)>,
    previous: Option<(i64, i64)>,
}

impl Lowest {
    /// Adds a value with something attached, and returns the smallest pair.
    fn add(&mut self, value: i64, attached: i64, now: Ns) -> (i64, i64) {
        if now.saturating_sub(self.started) > PERIOD {
            self.previous = self.current.take();
            self.started = now;
        }
        let new = (value, attached);
        let current = self.current.map_or(new, |old| old.min(new));
        self.current = Some(current);
        self.previous.map_or(current, |old| old.min(current))
    }
}

/// Learns from every [`Status`].
#[derive(Default)]
pub struct HostClock {
    round_trips: Lowest,
    delays: Lowest,
    /// Host time minus our time.
    offset: Option<i64>,
    pub round_trip: Duration,
    /// How long the newest status waited in queues.
    pub queueing: Duration,
}

impl HostClock {
    pub fn update(&mut self, status: &Status, now: Ns) {
        // Our time minus the host's: the one-way delay plus an unknown constant.
        let delay = now as i64 - status.time as i64;
        let (lowest, _) = self.delays.add(delay, 0, now);
        self.queueing = Duration::from_nanos((delay - lowest).max(0) as u64);
        if status.echo == 0 {
            return;
        }
        let round_trip = now as i64 - status.echo as i64 - status.echo_age as i64;
        if round_trip < 0 {
            return;
        }
        self.round_trip = Duration::from_nanos(round_trip as u64);
        // The quickest exchange had the least room for one way to be slower than the other.
        let offset = status.time as i64 + round_trip / 2 - now as i64;
        self.offset = Some(self.round_trips.add(round_trip, offset, now).1);
    }

    /// Converts a host time. The error is at most half of the shortest round trip.
    pub fn to_local(&self, host: Ns) -> Option<Ns> {
        let offset = self.offset?;
        u64::try_from(host as i64 - offset).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    /// A status for a report sent at `sent`, on a host whose clock is far ahead.
    fn exchange(clock: &mut HostClock, sent: Ns, there: u64, hold: u64, back: u64) {
        let ahead = 7_000_000 * MS;
        let status = Status {
            echo: sent,
            echo_age: hold,
            time: sent + there + hold + ahead,
            ..Default::default()
        };
        clock.update(&status, sent + there + hold + back);
    }

    #[test]
    fn finds_the_offset_from_the_quickest_exchange() {
        let mut clock = HostClock::default();
        assert_eq!(clock.to_local(5), None);
        exchange(&mut clock, 1000 * MS, 20 * MS, MS, 3 * MS);
        exchange(&mut clock, 1100 * MS, MS, 5 * MS, MS);
        exchange(&mut clock, 1200 * MS, 2 * MS, MS, 30 * MS);
        assert_eq!(clock.to_local((7_000_000 + 50) * MS), Some(50 * MS));
        assert_eq!(clock.round_trip, Duration::from_millis(32));
        assert_eq!(clock.queueing, Duration::from_millis(29));
    }

    #[test]
    fn forgets_old_values() {
        let mut clock = HostClock::default();
        exchange(&mut clock, MS, MS, 0, MS);
        for second in 1..=25 {
            exchange(&mut clock, second * 1000 * MS, MS, 0, 11 * MS);
        }
        // The way back became longer for good, so it is no longer called queueing.
        assert_eq!(clock.queueing, Duration::ZERO);
    }
}
