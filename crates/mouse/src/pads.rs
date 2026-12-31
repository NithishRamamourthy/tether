//! The gamepads of one computer on another: they go where the mouse is.
//!
//! What goes out is always everything, in packets that may get lost, because the next one brings it
//! again. Older versions, phones and TVs never look at these packets.

use crate::desk::Desk;
use input::Pads;
use input::gamepad::PadState;
use input::gamepad::watch::{Motors, Watcher};
use input::gamepad::xinput::XInput;
use net::Connection;
use proto::wire::{Control, InputEvent, PadChange};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const COUNT: usize = InputEvent::PADS;
type States = [Option<PadState>; COUNT];

/// So often it is said again when nothing is new.
const REPEAT: Duration = Duration::from_millis(100);
/// Without a word for this long, nobody touches them any more.
const SILENCE_LIMIT: Duration = Duration::from_millis(500);
/// While no gamepad could be meant, only to notice that this changes.
const IDLE: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq)]
enum Packet {
    /// They are counted, since an old one may come late.
    Pads(u32, States),
    Motors(Motors),
}

impl Packet {
    const PAD: usize = 13;

    fn encode(&self) -> Vec<u8> {
        match self {
            Self::Pads(count, states) => {
                let mut out = vec![1];
                out.extend(count.to_be_bytes());
                for state in states {
                    let s = state.unwrap_or_default();
                    out.push(state.is_some().into());
                    out.extend(s.buttons.to_be_bytes());
                    out.extend([s.triggers.0, s.triggers.1]);
                    for axis in [s.left.0, s.left.1, s.right.0, s.right.1] {
                        out.extend(axis.to_be_bytes());
                    }
                }
                out
            }
            Self::Motors(motors) => {
                let all = motors.iter().flat_map(|&(large, small)| [large, small]);
                std::iter::once(2).chain(all).collect()
            }
        }
    }

    /// The other side is paired, but nonsense is still only ignored.
    fn parse(bytes: &[u8]) -> Option<Self> {
        let (tag, rest) = bytes.split_first()?;
        match tag {
            1 => {
                let (count, rest) = rest.split_first_chunk()?;
                let (pads, []) = rest.as_chunks::<{ Self::PAD }>() else {
                    return None;
                };
                let states = pads.iter().map(|pad| {
                    let two = |at: usize| [pad[at], pad[at + 1]];
                    let axis = |at| i16::from_be_bytes(two(at));
                    (pad[0] != 0).then(|| PadState {
                        buttons: u16::from_be_bytes(two(1)),
                        triggers: (pad[3], pad[4]),
                        left: (axis(5), axis(7)),
                        right: (axis(9), axis(11)),
                        playstation: false,
                    })
                });
                let states: Vec<_> = states.collect();
                Some(Self::Pads(
                    u32::from_be_bytes(*count),
                    states.try_into().ok()?,
                ))
            }
            2 => {
                let (pairs, []) = rest.as_chunks::<2>() else {
                    return None;
                };
                let motors: Vec<_> = pairs.iter().map(|&[large, small]| (large, small)).collect();
                Some(Self::Motors(motors.try_into().ok()?))
            }
            _ => None,
        }
    }

    fn send(&self, link: &Connection) {
        // It fails if the other side takes no such packets. Then there are just no gamepads.
        let _ = link.send_datagram(self.encode().into());
    }
}

/// Sends the gamepads here to whoever has the mouse, until `ended`.
pub fn watch(desk: &Desk, ended: &AtomicBool) {
    // Without a raised priority it still works.
    let _ = media::process::raise_priority();
    let mut watcher = Watcher::new(XInput);
    let mut before: Option<u32> = None;
    let mut count = 0;
    let mut sent = Instant::now();
    while !ended.load(Relaxed) {
        let target = desk.pads_go_to();
        let motors = target.as_ref().map(|(.., motors)| *motors);
        let now = Instant::now();
        let number = target.as_ref().map(|(number, ..)| *number);
        if before != number {
            before = number;
            watcher.sent = Default::default();
        }
        let events = watcher.step(now, target.is_some(), &motors.unwrap_or_default());
        let Some((_, link, _)) = target else {
            std::thread::sleep(IDLE);
            continue;
        };
        let states = watcher.sent.map(|sent| sent.map(|(state, _)| state));
        let is_due = now - sent >= REPEAT && states.iter().any(Option::is_some);
        if is_due || !events.is_empty() {
            count += 1;
            sent = now;
            Packet::Pads(count, states).send(&link);
        }
        std::thread::sleep(watcher.pause(true));
    }
}

/// The gamepads that another computer has brought here, and what it says about ours.
pub struct Guests {
    link: Connection,
    pads: Pads,
    motors: Arc<Mutex<Motors>>,
    known: States,
    heard: Option<(u32, Instant)>,
}

fn lock(motors: &Mutex<Motors>) -> Motors {
    *motors
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Guests {
    pub fn new(link: Connection) -> Self {
        let motors = Arc::<Mutex<Motors>>::default();
        let say = {
            let (link, motors) = (link.clone(), motors.clone());
            move |message| {
                // That there is no driver is said in the settings.
                if let Control::Rumble { pad, large, small } = message {
                    let mut all = motors
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(motor) = all.get_mut(usize::from(pad)) {
                        *motor = (large, small);
                    }
                    Packet::Motors(*all).send(&link);
                }
            }
        };
        Self {
            link,
            pads: Pads::new(say),
            motors,
            known: Default::default(),
            heard: None,
        }
    }

    /// Returns how the gamepads there want those here to shake, if it says that.
    pub fn hear(&mut self, bytes: &[u8], may: bool) -> Option<Motors> {
        match Packet::parse(bytes)? {
            Packet::Motors(motors) => return Some(motors),
            Packet::Pads(count, states) if may => {
                let is_new = self.heard.is_none_or(|(last, _)| count > last);
                if is_new {
                    self.heard = Some((count, Instant::now()));
                    self.pads.let_go(false);
                    for (pad, change) in changes(&self.known, &states) {
                        self.pads.apply(pad, change);
                    }
                    self.known = states;
                }
            }
            Packet::Pads(..) => {}
        }
        None
    }

    /// To be called now and then.
    pub fn look(&mut self) {
        let Some((_, at)) = self.heard else { return };
        let is_silent = at.elapsed() > SILENCE_LIMIT;
        self.pads.let_go(is_silent);
        if !is_silent {
            Packet::Motors(lock(&self.motors)).send(&self.link);
        }
    }
}

fn changes(old: &States, new: &States) -> Vec<(u8, PadChange)> {
    let mut all = Vec::new();
    for (pad, (old, new)) in (0..).zip(old.iter().zip(new)) {
        match new {
            Some(new) => all.extend(new.changes(old.as_ref(), pad).into_iter().filter_map(
                |event| match event {
                    InputEvent::Pad { pad, change } => Some((pad, change)),
                    _ => None,
                },
            )),
            None if old.is_some() => all.push((pad, PadChange::Gone)),
            None => {}
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_round_trip_and_nonsense_is_ignored() {
        let held = PadState {
            buttons: 0x9001,
            triggers: (1, 255),
            left: (i16::MIN, 5),
            right: (-6, i16::MAX),
            playstation: false,
        };
        let states = [None, Some(held), Some(PadState::default()), None];
        let motors = [(1, 2), (3, 4), (0, 0), (255, 0)];
        for packet in [Packet::Pads(70_000, states), Packet::Motors(motors)] {
            let bytes = packet.encode();
            assert_eq!(Packet::parse(&bytes), Some(packet));
            for length in 0..bytes.len() {
                assert_eq!(Packet::parse(&bytes[..length]), None);
            }
        }
        assert_eq!(Packet::parse(&[9; 60]), None);

        let gone = changes(&states, &[None, None, Some(held), None]);
        assert_eq!(gone[0], (1, PadChange::Gone));
        assert!(gone[1..].iter().all(|(pad, _)| *pad == 2) && gone.len() == 5);
    }
}
