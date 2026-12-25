//! Keeps transfers from delaying the picture and the input.
//!
//! They share the network with the stream but not its connection, so priorities are not enough.
//! QUIC alone would fill the network's queues until packets are lost, and long before that the
//! stream would lower its quality (`host/src/rate.rs`, at 12 ms of waiting). So this watches the
//! round trip time and slows down at half of that.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Bytes a second. On a gigabit cable this leaves more than half to the stream.
const MAX: f64 = 50e6;
/// Slow, but a transfer always gets on.
const MIN: f64 = 1e6;
const START: f64 = 4e6;
/// How much more waiting than usual means that the network is full.
const QUEUE: Duration = Duration::from_millis(6);
const INTERVAL: Duration = Duration::from_millis(20);
/// What may be sent at once after a pause. Covers Windows' coarse timer.
const BURST: Duration = Duration::from_millis(20);
/// Data in flight or waiting to be sent, beyond what the round trip needs.
const SPARE: Duration = Duration::from_millis(25);

const MIN_WINDOW: u64 = 64 * 1024;

pub struct Pace(Mutex<State>);

struct State {
    rate: f64,
    /// The round trip time of an idle network.
    usual: Duration,
    changed: Instant,
    /// When everything sent so far fits the rate.
    free: Instant,
}

impl Pace {
    pub fn new(round_trip: Duration, now: Instant) -> Self {
        Self(Mutex::new(State {
            rate: START,
            usual: round_trip,
            changed: now,
            free: now,
        }))
    }

    /// Books `bytes`. Returns how long to wait before sending them, and how much the connection
    /// may keep unconfirmed.
    pub fn book(&self, bytes: usize, round_trip: Duration, now: Instant) -> (Duration, u64) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.adjust(round_trip, now);
        let start = now.checked_sub(BURST).map_or(now, |t| state.free.max(t));
        state.free = start + Duration::from_secs_f64(bytes as f64 / state.rate);
        let window = state.rate * (state.usual + SPARE).as_secs_f64();
        // The control stream needs some of it too.
        let window = (window as u64).max(MIN_WINDOW);
        (start.saturating_duration_since(now), window)
    }
}

impl State {
    fn adjust(&mut self, round_trip: Duration, now: Instant) {
        self.usual = self.usual.min(round_trip);
        if now - self.changed < INTERVAL.max(self.usual) {
            return;
        }
        self.changed = now;
        // The way may have become longer for good.
        self.usual += (round_trip - self.usual) / 500;
        // Over the internet, small changes mean nothing.
        let limit = QUEUE.max(self.usual / 4);
        self.rate = if round_trip - self.usual > limit {
            (self.rate * 0.8).max(MIN)
        } else {
            (self.rate * 1.05).min(MAX)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIECE: usize = 16 * 1024;

    /// Sends for `seconds` through a network with a limited rate and one queue. Returns the bytes
    /// a second and the longest wait in the queue, both without the first second.
    fn send(capacity: f64, idle: Duration, seconds: u32) -> (f64, Duration) {
        let start = Instant::now();
        let pace = Pace::new(idle, start);
        let (mut now, mut queue_empty) = (start, start);
        let (mut sent, mut longest) = (0, Duration::ZERO);
        while now < start + Duration::from_secs(seconds.into()) {
            let queue = queue_empty.saturating_duration_since(now);
            let (wait, _) = pace.book(PIECE, idle + queue, now);
            now += wait;
            queue_empty = queue_empty.max(now) + Duration::from_secs_f64(PIECE as f64 / capacity);
            if now > start + Duration::from_secs(1) {
                sent += PIECE;
                longest = longest.max(queue_empty - now);
            }
        }
        (sent as f64 / f64::from(seconds - 1), longest)
    }

    #[test]
    fn a_full_network_slows_it_down() {
        for (mbps, idle) in [(100.0, 2), (300.0, 4), (50.0, 30)] {
            let capacity = mbps * 1e6 / 8.0;
            let (rate, queue) = send(capacity, Duration::from_millis(idle), 10);
            assert!(
                queue < Duration::from_millis(20),
                "{mbps} Mbit/s: {queue:?}"
            );
            assert!(rate > capacity * 0.6, "{mbps} Mbit/s: {rate}");
        }
    }

    #[test]
    fn a_free_network_is_used_up_to_the_limit() {
        let (rate, _) = send(1e9, Duration::from_millis(1), 5);
        assert!((0.9 * MAX..1.05 * MAX).contains(&rate), "{rate}");
    }
}
