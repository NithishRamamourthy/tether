//! Passes compressed frames from one thread to the next.
//!
//! Every frame references the one before it, so nothing put in here is dropped unless a keyframe
//! replaces it.
//! The queue stays short because the host waits for room *before* it captures. A slow
//! viewer therefore lowers the capture rate instead of building up old frames.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub struct Handoff<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
    capacity: usize,
}

struct State<T> {
    pending: VecDeque<T>,
    closed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Taken<T> {
    /// Everything that was pending, oldest first. Never empty.
    Items(VecDeque<T>),
    TimedOut,
    /// Closed, and every item has been taken.
    Closed,
}

impl<T> Handoff<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(State {
                pending: VecDeque::new(),
                closed: false,
            }),
            changed: Condvar::new(),
            capacity,
        }
    }

    /// Blocks while the queue is full. Returns the time spent blocked, or `None` once closed.
    pub fn wait_for_room(&self) -> Option<Duration> {
        let state = self.lock();
        if state.closed {
            return None;
        }
        if state.pending.len() < self.capacity {
            return Some(Duration::ZERO);
        }
        let start = Instant::now();
        let state = self
            .changed
            .wait_while(state, |s| !s.closed && s.pending.len() >= self.capacity)
            .unwrap_or_else(PoisonError::into_inner);
        (!state.closed).then(|| start.elapsed())
    }

    /// Adds an item without blocking. The only producer calls `wait_for_room` first.
    /// Returns false if the queue is closed.
    pub fn push(&self, item: T) -> bool {
        let mut state = self.lock();
        if state.closed {
            return false;
        }
        state.pending.push_back(item);
        self.changed.notify_all();
        true
    }

    /// Drops what is waiting and adds this item instead. For an item that needs none of them.
    pub fn replace(&self, item: T) -> bool {
        let mut state = self.lock();
        if state.closed {
            return false;
        }
        state.pending.clear();
        state.pending.push_back(item);
        self.changed.notify_all();
        true
    }

    /// How many items are waiting.
    pub fn len(&self) -> usize {
        self.lock().pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn take_all(&self, timeout: Duration) -> Taken<T> {
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.lock(), timeout, |s| !s.closed && s.pending.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        if !state.pending.is_empty() {
            let items = std::mem::take(&mut state.pending);
            self.changed.notify_all();
            Taken::Items(items)
        } else if state.closed {
            Taken::Closed
        } else {
            Taken::TimedOut
        }
    }

    /// Refuses new items and wakes both sides. Pending items can still be taken.
    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn a_slow_reader_gets_every_item_in_order() {
        let handoff = Handoff::new(2);
        let received = thread::scope(|scope| {
            scope.spawn(|| {
                for n in 0..500 {
                    handoff.wait_for_room().unwrap();
                    assert!(handoff.push(n));
                }
                handoff.close();
            });
            let mut received = Vec::new();
            loop {
                match handoff.take_all(LONG) {
                    Taken::Items(items) => {
                        assert!(items.len() <= 2);
                        received.extend(items);
                        if received.len() % 50 == 0 {
                            thread::sleep(Duration::from_millis(1));
                        }
                    }
                    Taken::Closed => break received,
                    Taken::TimedOut => panic!("timed out"),
                }
            }
        });
        assert_eq!(received, (0..500).collect::<Vec<_>>());
    }

    #[test]
    fn an_empty_queue_times_out() {
        let handoff = Handoff::<u32>::new(2);
        assert_eq!(handoff.take_all(Duration::from_millis(1)), Taken::TimedOut);
    }

    #[test]
    fn room_is_free_until_full() {
        let handoff = Handoff::new(1);
        assert_eq!(handoff.wait_for_room(), Some(Duration::ZERO));
        handoff.push(1);
        thread::scope(|scope| {
            let waiter = scope.spawn(|| handoff.wait_for_room());
            thread::sleep(Duration::from_millis(20));
            assert!(!waiter.is_finished());
            handoff.take_all(LONG);
            assert!(waiter.join().unwrap().is_some());
        });
    }

    #[test]
    fn closing_wakes_a_waiting_reader() {
        let handoff = Handoff::<u32>::new(1);
        thread::scope(|scope| {
            let reader = scope.spawn(|| handoff.take_all(LONG));
            thread::sleep(Duration::from_millis(20));
            handoff.close();
            assert_eq!(reader.join().unwrap(), Taken::Closed);
        });
    }

    #[test]
    fn closing_wakes_a_waiting_writer() {
        let handoff = Handoff::new(1);
        handoff.push(1);
        thread::scope(|scope| {
            let writer = scope.spawn(|| handoff.wait_for_room());
            thread::sleep(Duration::from_millis(20));
            handoff.close();
            assert_eq!(writer.join().unwrap(), None);
        });
    }

    #[test]
    fn pending_items_survive_closing() {
        let handoff = Handoff::new(2);
        handoff.push(1);
        handoff.close();
        assert!(!handoff.push(2));
        assert_eq!(handoff.take_all(LONG), Taken::Items([1].into()));
        assert_eq!(handoff.take_all(LONG), Taken::Closed);
    }
}
