//! One recording of what this machine plays, for all viewers.

use crate::shared::lock;
use audio::capture::{self, Problem, Slice};
use media::clock::Ns;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

/// In slices of 5 ms. Whoever is further behind has worse problems than a gap.
const QUEUE: usize = 40;

#[derive(Clone)]
pub enum Heard {
    Slice(Arc<Slice>, Ns),
    /// Why there may be no sound.
    Problem(Problem),
}

type Record = fn(&Recorder);

pub struct Recorder {
    state: Mutex<State>,
    /// Runs until `is_over`, and calls `tell`.
    record: Record,
}

struct State {
    listeners: Vec<(u64, SyncSender<Heard>)>,
    next: u64,
    running: bool,
    /// Who comes later should know it too.
    problem: Option<Problem>,
}

static RECORDER: Recorder = Recorder::new(|recorder| {
    let mut over = false;
    let stopping = std::cell::RefCell::new(|| {
        over = over || recorder.is_over();
        over
    });
    capture::run(
        || stopping.borrow_mut()(),
        |slice, time| recorder.tell(Heard::Slice(Arc::new(*slice), time)),
        |problem| recorder.tell(Heard::Problem(problem)),
    );
});

/// Hears the recording until it is dropped.
pub struct Listener {
    recorder: &'static Recorder,
    number: u64,
    pub heard: Receiver<Heard>,
}

pub fn listen() -> std::io::Result<Listener> {
    RECORDER.listen()
}

impl Recorder {
    const fn new(record: Record) -> Self {
        Self {
            state: Mutex::new(State {
                listeners: Vec::new(),
                next: 0,
                running: false,
                problem: None,
            }),
            record,
        }
    }

    fn listen(&'static self) -> std::io::Result<Listener> {
        let (sender, heard) = sync_channel(QUEUE);
        let mut state = lock(&self.state);
        let number = state.next;
        state.next += 1;
        if !state.running {
            state.problem = None;
            std::thread::Builder::new()
                .name("host recording".into())
                .spawn(|| {
                    let _ = media::process::raise_priority();
                    (self.record)(self);
                })?;
            state.running = true;
        }
        if let Some(problem) = &state.problem {
            let _ = sender.try_send(Heard::Problem(problem.clone()));
        }
        state.listeners.push((number, sender));
        Ok(Listener {
            recorder: self,
            number,
            heard,
        })
    }

    /// Whether nobody listens any more. If so, the thread has to end, because the next listener
    /// starts another.
    fn is_over(&self) -> bool {
        let mut state = lock(&self.state);
        if state.listeners.is_empty() {
            state.running = false;
        }
        !state.running
    }

    fn tell(&self, heard: Heard) {
        let mut state = lock(&self.state);
        state.problem = match &heard {
            Heard::Slice(..) => None,
            Heard::Problem(problem) => Some(problem.clone()),
        };
        for (_, listener) in &state.listeners {
            let _ = listener.try_send(heard.clone());
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let mut state = lock(&self.recorder.state);
        state.listeners.retain(|(number, _)| *number != self.number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    use std::time::Duration;

    #[test]
    fn it_records_once_and_only_while_someone_listens() {
        static NOW: AtomicU32 = AtomicU32::new(0);
        static FAKE: Recorder = Recorder::new(|recorder| {
            NOW.fetch_add(1, SeqCst);
            recorder.tell(Heard::Problem(Problem::NoOutput));
            while !recorder.is_over() {
                std::thread::sleep(Duration::from_millis(1));
            }
            NOW.fetch_sub(1, SeqCst);
        });
        let wait = |listener: &Listener| {
            let heard = listener.heard.recv_timeout(Duration::from_secs(5));
            assert!(matches!(heard, Ok(Heard::Problem(Problem::NoOutput))));
        };
        for _ in 0..3 {
            let first = FAKE.listen().unwrap();
            wait(&first);
            let second = FAKE.listen().unwrap();
            wait(&second);
            assert_eq!(NOW.load(SeqCst), 1);
            drop(first);
            std::thread::sleep(Duration::from_millis(5));
            assert_eq!(NOW.load(SeqCst), 1);
            let mut slow = 0;
            for _ in 0..QUEUE * 2 {
                FAKE.tell(Heard::Slice(Arc::new([0.0; _]), 7));
                slow += 1;
            }
            // Nothing waited for it.
            assert_eq!((slow, second.heard.try_iter().count()), (QUEUE * 2, QUEUE));
            drop(second);
            while NOW.load(SeqCst) > 0 {
                std::thread::yield_now();
            }
        }
    }
}
