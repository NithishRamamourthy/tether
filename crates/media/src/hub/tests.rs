use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::thread;

const MS: Duration = Duration::from_millis(1);

/// Makes an image every `every`, unless told otherwise.
struct Fake {
    every: Duration,
    made: u64,
    inside: Arc<AtomicBool>,
    orders: Arc<AtomicU64>,
}

const RESIZE: u64 = 1;
const BREAK: u64 = 2;
const STILL: u64 = 3;

impl Source for Fake {
    type Frame = u64;

    fn next(&mut self, timeout: Duration) -> Result<Event<u64>> {
        assert!(!self.inside.swap(true, SeqCst), "two captured at once");
        let event = match self.orders.load(SeqCst) {
            RESIZE => {
                self.orders.store(0, SeqCst);
                Ok(Event::Resized(size(2)))
            }
            BREAK => Err(MediaError::Unsupported("test".into())),
            STILL => {
                thread::sleep(timeout);
                Ok(Event::Idle)
            }
            _ if timeout < self.every => {
                thread::sleep(timeout);
                Ok(Event::Idle)
            }
            _ => {
                thread::sleep(self.every);
                self.made += 1;
                Ok(Event::Frame(self.made))
            }
        };
        self.inside.store(false, SeqCst);
        event
    }
}

fn size(n: u32) -> Size {
    Size {
        width: n * 100,
        height: n * 50,
    }
}

fn hub(every: Duration) -> (Arc<Hub<Fake>>, Arc<AtomicU64>) {
    let orders = Arc::new(AtomicU64::new(0));
    let fake = Fake {
        every,
        made: 0,
        inside: Arc::default(),
        orders: orders.clone(),
    };
    (Arc::new(Hub::new(fake, size(1))), orders)
}

/// Looks for `time`, taking `work` for each image. Returns the images.
fn watch(hub: &Hub<Fake>, time: Duration, work: Duration) -> Vec<u64> {
    let (mut seen, mut got, start) = (Seen::default(), Vec::new(), Instant::now());
    while start.elapsed() < time {
        if let Event::Frame(n) = hub.next(&mut seen, 20 * MS).unwrap() {
            got.push(n);
            thread::sleep(work);
        }
    }
    got
}

#[test]
fn one_viewer_gets_every_image_in_order() {
    let (hub, _) = hub(MS);
    let got = watch(&hub, 100 * MS, Duration::ZERO);
    assert!(got.len() > 5);
    assert!(got.iter().copied().eq(1..=got.len() as u64), "{got:?}");
}

#[test]
fn a_slow_viewer_does_not_hold_up_the_others() {
    let (hub, _) = hub(2 * MS);
    let views = [0, 0, 60].map(|work| {
        let hub = hub.clone();
        thread::spawn(move || watch(&hub, 400 * MS, work * MS))
    });
    let [a, b, slow] = views.map(|view| view.join().unwrap());
    for got in [&a, &b, &slow] {
        assert!(got.is_sorted_by(|x, y| x < y), "twice the same: {got:?}");
    }
    assert!(slow.len() < 10);
    // Generous: other tests keep the processor busy.
    assert!(a.len() > 3 * slow.len() && b.len() > 3 * slow.len());
}

#[test]
fn who_joins_late_gets_the_picture_that_is_there() {
    let (hub, orders) = hub(MS);
    let mut first = Seen::default();
    while !matches!(hub.next(&mut first, 20 * MS).unwrap(), Event::Frame(_)) {}
    orders.store(STILL, SeqCst);
    let mut late = Seen::default();
    assert!(matches!(
        hub.next(&mut late, Duration::ZERO).unwrap(),
        Event::Frame(_)
    ));
    assert!(matches!(hub.next(&mut late, MS).unwrap(), Event::Idle));
}

#[test]
fn everyone_hears_of_a_new_size_once_and_gets_no_old_image() {
    let (hub, orders) = hub(MS);
    let mut views = [Seen::default(); 3];
    for view in &mut views {
        while !matches!(hub.next(view, 20 * MS).unwrap(), Event::Frame(_)) {}
    }
    orders.store(RESIZE, SeqCst);
    while orders.load(SeqCst) == RESIZE {
        let _ = hub.next(&mut views[0], 5 * MS).unwrap();
    }
    let mut told = views.map(|view| view.sizes);
    for (view, told) in views.iter_mut().zip(&mut told) {
        while *told == 0 {
            if let Event::Resized(new) = hub.next(view, 5 * MS).unwrap() {
                assert_eq!(new, size(2));
                *told += 1;
            }
        }
        assert!(!matches!(
            hub.next(view, 5 * MS).unwrap(),
            Event::Resized(_)
        ));
    }
}

#[test]
fn a_broken_capture_ends_all_and_is_let_go() {
    let (hub, orders) = hub(MS);
    orders.store(BREAK, SeqCst);
    let mut views = [Seen::default(); 2];
    for view in &mut views {
        assert!(hub.next(view, 5 * MS).is_err());
    }
    assert!(lock(&hub.source).is_none());
}

#[test]
fn it_returns_in_time_while_another_one_captures() {
    let (hub, orders) = hub(MS);
    orders.store(STILL, SeqCst);
    let other = thread::spawn({
        let hub = hub.clone();
        move || drop(hub.next(&mut Seen::default(), 300 * MS))
    });
    thread::sleep(30 * MS);
    let start = Instant::now();
    let event = hub.next(&mut Seen::default(), 10 * MS).unwrap();
    assert!(matches!(event, Event::Idle));
    assert!(start.elapsed() < 200 * MS);
    other.join().unwrap();
}
