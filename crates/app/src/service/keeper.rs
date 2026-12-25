//! Decides when the agent has to run, and in which session. It does nothing itself.

use std::time::Duration;

/// An agent that ran for this long was fine, and whatever ended it was something new.
const GOOD_RUN: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// How often to look, even if nothing seems to happen.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Nothing,
    Start(u32),
    /// The agent is in the wrong session.
    Stop,
}

/// Times count from any fixed moment.
#[derive(Default)]
pub struct Keeper {
    running: Option<(u32, Duration)>,
    /// The session of the last start.
    last: Option<u32>,
    failures: u32,
    not_before: Duration,
}

impl Keeper {
    /// `active` is the session at this machine's screen. For a moment there is none while users
    /// change.
    pub fn decide(&self, now: Duration, active: Option<u32>) -> Order {
        // Services live in session zero. It never has a screen.
        let active = active.filter(|&session| session != 0);
        match (self.running, active) {
            (Some((session, _)), Some(active)) if session != active => Order::Stop,
            (None, Some(active)) if self.last != Some(active) || now >= self.not_before => {
                Order::Start(active)
            }
            _ => Order::Nothing,
        }
    }

    /// How long nothing will change, unless something happens.
    pub fn wait(&self, now: Duration) -> Duration {
        if self.running.is_some() || self.not_before <= now {
            LOOK_AGAIN
        } else {
            LOOK_AGAIN.min(self.not_before - now)
        }
    }

    pub fn started(&mut self, now: Duration, session: u32) {
        if self.last != Some(session) {
            self.failures = 0;
        }
        self.running = Some((session, now));
        self.last = Some(session);
    }

    /// It ended by itself.
    pub fn ended(&mut self, now: Duration) {
        if let Some((_, since)) = self.running.take()
            && now.saturating_sub(since) >= GOOD_RUN
        {
            self.failures = 0;
        }
        self.failed(now);
    }

    /// It could not be started.
    pub fn did_not_start(&mut self, now: Duration, session: u32) {
        self.started(now, session);
        self.ended(now);
    }

    /// We ended it on purpose.
    pub fn stopped(&mut self) {
        self.running = None;
        self.failures = 0;
        self.not_before = Duration::ZERO;
    }

    fn failed(&mut self, now: Duration) {
        let wait = Duration::from_secs(1 << self.failures.min(10));
        self.failures += 1;
        self.not_before = now + wait.min(LONGEST_WAIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn the_agent_follows_the_session_at_the_screen() {
        let mut keeper = Keeper::default();
        assert_eq!(keeper.decide(at(0), None), Order::Nothing);
        assert_eq!(keeper.decide(at(0), Some(0)), Order::Nothing);
        assert_eq!(keeper.decide(at(0), Some(1)), Order::Start(1));
        keeper.started(at(0), 1);
        assert_eq!(keeper.decide(at(1), Some(1)), Order::Nothing);
        // Between two sessions there is none. That alone is no reason to stop.
        assert_eq!(keeper.decide(at(2), None), Order::Nothing);
        assert_eq!(keeper.decide(at(2), Some(2)), Order::Stop);
        keeper.stopped();
        assert_eq!(keeper.decide(at(2), Some(2)), Order::Start(2));
        keeper.started(at(2), 2);
        // And back again, at once.
        assert_eq!(keeper.decide(at(3), Some(1)), Order::Stop);
        keeper.stopped();
        assert_eq!(keeper.decide(at(3), Some(1)), Order::Start(1));
    }

    #[test]
    fn signing_out_ends_the_agent_and_the_next_session_does_not_wait() {
        let mut keeper = Keeper::default();
        keeper.started(at(0), 1);
        keeper.ended(at(5));
        assert_eq!(keeper.decide(at(5), Some(1)), Order::Nothing);
        assert_eq!(keeper.decide(at(5), Some(2)), Order::Start(2));
    }

    #[test]
    fn repeated_failures_wait_longer_up_to_a_limit() {
        let (mut keeper, mut now) = (Keeper::default(), at(0));
        let mut waits = Vec::new();
        for _ in 0..12 {
            assert_eq!(keeper.decide(now, Some(1)), Order::Start(1));
            keeper.did_not_start(now, 1);
            let failed = now;
            while keeper.decide(now, Some(1)) == Order::Nothing {
                let wait = keeper.wait(now);
                assert!(wait > Duration::ZERO && wait <= LOOK_AGAIN);
                now += wait;
            }
            waits.push((now - failed).as_secs());
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60, 60, 60, 60]);

        // A long run makes up for them.
        keeper.started(now, 1);
        keeper.ended(now + GOOD_RUN);
        assert_eq!(keeper.wait(now + GOOD_RUN), at(1));
    }
}
