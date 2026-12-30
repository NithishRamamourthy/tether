//! The mouse and keyboard of another device on one that has none, such as a TV or a phone: of a PC
//! whose pointer comes over the edge of its screen, or of a phone that serves as remote.
//!
//! The other side of a shared mouse is in the crate `mouse`. This one has no hands of its own to
//! lend, so it only takes the pointer in, and gives it back at the edge where it came from.

use crate::hands::{Hand, Hands};
use net::Mouse;
use proto::mouse::{Message, STEPS, Side};
use proto::wire::InputEvent;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::{Instant, interval, sleep_until, timeout};

const ALIVE_INTERVAL: Duration = Duration::from_millis(300);
const SILENCE_LIMIT: Duration = Duration::from_millis(2000);
/// A screen shows no more than this, and what comes meanwhile becomes one movement.
const PACE: Duration = Duration::from_millis(8);
/// Nobody wants an arrow in the film.
const REST: Duration = Duration::from_secs(4);
/// How far one has to push against the edge to leave, in the units of the way below.
const PUSH: f32 = 90.0;
/// So many units of 1/96 inch, as a PC counts them, lead across the longer side of the screen.
const ACROSS: f32 = 1280.0;

/// What the device should do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Show the pointer here. 65535 is the right or bottom edge.
    Point(u16, u16),
    Hide,
    Hand(Hand),
}

/// Where the pointer is, as parts of the screen.
struct Arrow {
    x: f32,
    y: f32,
    push: f32,
}

impl Arrow {
    /// Where it appears when it comes in at this part of a side.
    fn entry(side: Option<Side>, at: u16) -> Self {
        let at = f32::from(at) / 65535.0;
        let (x, y) = match side {
            Some(Side::Left) => (0.0, at),
            Some(Side::Right) => (1.0, at),
            Some(Side::Above) => (at, 0.0),
            Some(Side::Below) => (at, 1.0),
            None => (0.5, 0.5),
        };
        Self { x, y, push: 0.0 }
    }

    /// Moves it on a screen of this size. Returns the part of the edge where it leaves, if one has
    /// pushed enough against the `side` where the other device is.
    fn go(&mut self, (dx, dy): (i32, i32), (w, h): (f32, f32), side: Option<Side>) -> Option<u16> {
        let units = |steps: i32| steps as f32 / STEPS;
        let longer = w.max(h).max(1.0);
        let x = self.x + units(dx) * longer / ACROSS / w.max(1.0);
        let y = self.y + units(dy) * longer / ACROSS / h.max(1.0);
        (self.x, self.y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        let (is_beyond, way, along) = match side? {
            Side::Left => (x < 0.0, -dx, self.y),
            Side::Right => (x > 1.0, dx, self.y),
            Side::Above => (y < 0.0, -dy, self.x),
            Side::Below => (y > 1.0, dy, self.x),
        };
        self.push = if is_beyond {
            self.push + units(way)
        } else {
            0.0
        };
        (self.push >= PUSH).then_some((along * 65535.0) as u16)
    }

    fn place(&self) -> (u16, u16) {
        let whole = |part: f32| (part * 65535.0) as u16;
        (whole(self.x), whole(self.y))
    }
}

/// Takes in the mouse of `link` until either side ends it. `screen` is asked for the size again and
/// again, since a phone can be turned, and `may` whether this is still allowed.
pub async fn serve(
    link: Mouse,
    screen: impl Fn() -> (u32, u32),
    may: impl Fn() -> bool,
    mut act: impl FnMut(Act),
) {
    let connection = link.connection.clone();
    let (mut to_peer, mut from_peer) = link.stream;
    // Reading a message must not be cut short, so it gets its own task.
    let (forward, mut incoming) = unbounded_channel();
    let reader = tokio::spawn(async move {
        let mut bytes = [0; Message::LEN];
        while let Ok(Ok(())) = timeout(SILENCE_LIMIT, from_peer.read_exact(&mut bytes)).await {
            // The other side is paired, but nonsense from it still ends this.
            let Ok(message) = Message::parse(&bytes) else {
                return;
            };
            if forward.send(message).is_err() {
                return;
            }
        }
    });
    let mut beat = interval(ALIVE_INTERVAL);
    let mut hands = Hands::default();
    let mut side = None;
    // Only while the mouse is here.
    let mut arrow: Option<Arrow> = None;
    let (mut shown, mut last) = (false, Instant::now());
    let mut next = None;
    loop {
        let message = match next.take() {
            Some(message) => message,
            None => tokio::select! {
                message = incoming.recv() => match message {
                    Some(message) => message,
                    None => break,
                },
                _ = beat.tick() => {
                    let alive = Message::Alive.encode();
                    let told = timeout(SILENCE_LIMIT, to_peer.write_all(&alive));
                    if !may() || !matches!(told.await, Ok(Ok(()))) {
                        break;
                    }
                    continue;
                }
                () = sleep_until(last + REST), if shown => {
                    shown = false;
                    act(Act::Hide);
                    continue;
                }
            },
        };
        match message {
            Message::Neighbour(there) => side = Some(there),
            Message::Enter { at } => {
                let new = Arrow::entry(side, at);
                let (x, y) = new.place();
                arrow = Some(new);
                hands.take(InputEvent::MoveTo { x, y });
                act(Act::Point(x, y));
                (shown, last) = (true, Instant::now());
            }
            // The other device needs its mouse for itself.
            Message::Take | Message::Pause(_) => {
                arrow = None;
                pass(hands.take(InputEvent::ReleaseAll), &mut act);
                if std::mem::take(&mut shown) {
                    act(Act::Hide);
                }
            }
            Message::Alive => {}
            Message::Input(InputEvent::MoveBy { dx, dy }) => {
                let Some(here) = &mut arrow else { continue };
                sleep_until(last + PACE).await;
                let mut way = (i32::from(dx), i32::from(dy));
                while let Ok(message) = incoming.try_recv() {
                    let Message::Input(InputEvent::MoveBy { dx, dy }) = message else {
                        next = Some(message);
                        break;
                    };
                    way = (way.0 + i32::from(dx), way.1 + i32::from(dy));
                }
                let (width, height) = screen();
                let leaves = here.go(way, (width as f32, height as f32), side);
                if let Some(at) = leaves.filter(|_| !hands.is_down()) {
                    arrow = None;
                    shown = false;
                    act(Act::Hide);
                    let enter = Message::Enter { at }.encode();
                    let told = timeout(SILENCE_LIMIT, to_peer.write_all(&enter)).await;
                    if !matches!(told, Ok(Ok(()))) {
                        break;
                    }
                    continue;
                }
                let (x, y) = here.place();
                act(Act::Point(x, y));
                (shown, last) = (true, Instant::now());
                pass(hands.take(InputEvent::MoveTo { x, y }), &mut act);
            }
            // It may still be on its way when the mouse has already left.
            Message::Input(event) if arrow.is_some() => {
                pass(hands.take(event), &mut act);
            }
            Message::Input(_) => {}
        }
    }
    reader.abort();
    pass(hands.take(InputEvent::ReleaseAll), &mut act);
    if shown {
        act(Act::Hide);
    }
    connection.close(100u32.into(), b"");
}

fn pass(hand: Option<Hand>, act: &mut impl FnMut(Act)) {
    if let Some(hand) = hand {
        act(Act::Hand(hand));
    }
}

/// Works on the other device with `events`, as a remote does, until there are no more. Movements are
/// in units of 1/96 inch. Fails if the other device or the network ends it.
pub async fn steer(link: Mouse, mut events: UnboundedReceiver<InputEvent>) -> net::Result<()> {
    let connection = link.connection.clone();
    let (mut to_peer, mut from_peer) = link.stream;
    let hear = async {
        let mut bytes = [0; Message::LEN];
        while let Ok(Ok(())) = timeout(SILENCE_LIMIT, from_peer.read_exact(&mut bytes)).await {}
    };
    let tell = async {
        let mut beat = interval(ALIVE_INTERVAL);
        let mut message = Message::Enter { at: 0 };
        while to_peer.write_all(&message.encode()).await.is_ok() {
            let event = tokio::select! {
                event = events.recv() => event,
                _ = beat.tick() => {
                    message = Message::Alive;
                    continue;
                }
            };
            let steps = |by: i16| (f32::from(by) * STEPS).clamp(-32768.0, 32767.0) as i16;
            message = Message::Input(match event {
                Some(InputEvent::MoveBy { dx, dy }) => InputEvent::MoveBy {
                    dx: steps(dx),
                    dy: steps(dy),
                },
                Some(event) => event,
                None => return,
            });
        }
        // The other task finds out why.
        std::future::pending().await
    };
    let is_done = tokio::select! {
        () = hear => false,
        () = tell => true,
    };
    let why = connection.close_reason();
    connection.close(0u32.into(), b"");
    match why {
        _ if is_done => Ok(()),
        Some(why) => Err(why.into()),
        None => Err(net::Error::Unreachable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use net::{Event, Node, Store};
    use proto::wire::MouseButton;

    const TV: (f32, f32) = (1920.0, 1080.0);

    #[test]
    fn the_arrow_goes_as_far_down_as_across_and_leaves_only_where_it_came_from() {
        let steps = |units: i32| units * STEPS as i32;
        let mut arrow = Arrow::entry(None, 0);
        arrow.go((steps(128), steps(72)), TV, None);
        assert!((arrow.x - 0.6).abs() < 0.001 && (arrow.y - 0.6).abs() < 0.001);
        assert_eq!(arrow.go((steps(-9999), steps(9999)), TV, None), None);
        assert_eq!(arrow.place(), (0, u16::MAX));

        let left = Some(Side::Left);
        let mut arrow = Arrow::entry(left, 32768);
        assert_eq!(arrow.go((steps(-50), 0), TV, left), None);
        assert_eq!(arrow.go((steps(1), 0), TV, left), None, "it begins anew");
        assert_eq!(arrow.go((steps(-60), 0), TV, left), None);
        assert!(arrow.go((steps(-60), 0), TV, left).is_some());
        assert_eq!(arrow.go((0, steps(-9999)), TV, left), None);
    }

    /// Both sides over the network, as phone and TV.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_works_on_a_tv() {
        let folder = std::env::temp_dir().join(format!("tether-guest-{}", std::process::id()));
        let node = |name: &str| {
            let store = Store::with_key(folder.join(name), &[7; 32]).unwrap();
            Node::bind(([127, 0, 0, 1], 0).into(), name, store).unwrap()
        };
        let ((tv, mut events), (phone, _)) = (node("tv"), node("phone"));
        let address = [tv.address().unwrap()];
        let pin = tv.show_pin().unwrap();
        phone.pair(&address, None, &pin).await.unwrap();
        let link = phone.mouse(&address, tv.id()).await.unwrap();
        let link_at_tv = loop {
            if let Some(Event::Mouse(link)) = events.recv().await {
                break link;
            }
        };
        let (told, mut acts) = unbounded_channel();
        let act = move |act| drop(told.send(act));
        let served = tokio::spawn(serve(link_at_tv, || (1920, 1080), || true, act));
        let (send, all) = unbounded_channel();
        let steering = tokio::spawn(steer(link, all));
        let button = |down| InputEvent::Button {
            button: MouseButton::Left,
            down,
        };
        for event in [
            InputEvent::MoveBy { dx: 100, dy: 0 },
            InputEvent::MoveBy { dx: 28, dy: 72 },
            button(true),
            button(false),
            InputEvent::Text('ä'),
        ] {
            send.send(event).unwrap();
        }
        let mut seen = Vec::new();
        while seen.last() != Some(&Act::Hand(Hand::Text('ä'))) {
            let soon = Duration::from_secs(10);
            seen.push(timeout(soon, acts.recv()).await.unwrap().unwrap());
        }
        assert_eq!(seen[0], Act::Point(32767, 32767));
        let press = seen
            .iter()
            .position(|a| matches!(a, Act::Hand(Hand::Down(_))));
        let press = press.unwrap();
        let Act::Hand(Hand::Down((x, y))) = seen[press] else {
            unreachable!()
        };
        assert_eq!(seen[press - 1], Act::Point(x, y));
        assert!((39_310..39_332).contains(&x) && (39_310..39_332).contains(&y));
        assert_eq!(seen[press + 1], Act::Hand(Hand::Up));

        // The page on the phone is closed.
        drop(send);
        steering.await.unwrap().unwrap();
        served.await.unwrap();
        assert_eq!(acts.recv().await, Some(Act::Hide));
        let _ = std::fs::remove_dir_all(folder);
    }
}
