//! Delivers every input event once and in order, over a network that loses packets.
//!
//! Each packet repeats all events that the host has not confirmed. So a lost packet costs only
//! the time until the next one, and that is often the next mouse movement.

use proto::wire::{InputEvent, InputPacket, PadChange, Phase};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Movements this close together share a packet.
const MOVE_INTERVAL: Duration = Duration::from_millis(1);
/// Sticks tremble all the time, and would fill the air with packets.
const PAD_INTERVAL: Duration = Duration::from_millis(4);
const MIN_RESEND: Duration = Duration::from_millis(10);
/// Beyond this many unconfirmed events, movements are dropped. Keys never are.
const MAX_WAITING: usize = 1000;

/// The viewer's side.
#[derive(Default)]
pub struct Outbox {
    /// The number of the oldest event in `events`.
    first: u32,
    events: VecDeque<InputEvent>,
    /// How many of `events` have been sent at least once.
    sent: usize,
    sent_at: Option<Instant>,
    /// Something is waiting that is not just a movement.
    urgent: bool,
}

impl Outbox {
    pub fn push(&mut self, event: InputEvent) {
        let movement = is_movement(&event);
        if let InputEvent::Pad { .. } | InputEvent::Touch { .. } = event {
            if movement && self.replace_movement(event) {
                return;
            }
        } else if movement {
            // Only an event that was never sent may still change.
            if self.sent < self.events.len()
                && let Some(last) = self.events.back_mut()
                && let Some(merged) = merge(*last, event)
            {
                *last = merged;
                return;
            }
            if self.events.len() >= MAX_WAITING {
                return;
            }
        }
        self.urgent |= !movement;
        self.events.push_back(event);
    }

    /// Sticks, triggers and fingers are never dropped, because the last position must arrive. Instead, a
    /// new position takes the place of an unsent one, unless a key or button came in between.
    fn replace_movement(&mut self, event: InputEvent) -> bool {
        let unsent = self.events.iter_mut().skip(self.sent).rev();
        for old in unsent.take_while(|old| is_movement(old)) {
            if same_part(*old, event) {
                *old = event;
                return true;
            }
        }
        false
    }

    /// Writes a packet to `out` if one should be sent now.
    pub fn packet(&mut self, round_trip: Duration, now: Instant, out: &mut Vec<u8>) -> bool {
        let elapsed = self.sent_at.map(|at| now.saturating_duration_since(at));
        let new = self.sent < self.events.len() && self.sent < InputPacket::MAX_EVENTS;
        let resend = (round_trip + round_trip / 2).max(MIN_RESEND);
        let only_pads = || {
            let mut unsent = self.events.iter().skip(self.sent);
            unsent.all(|event| matches!(event, InputEvent::Pad { .. }))
        };
        let due = if self.events.is_empty() {
            false
        } else if new {
            let interval = if only_pads() {
                PAD_INTERVAL
            } else {
                MOVE_INTERVAL
            };
            self.urgent || elapsed.is_none_or(|e| e >= interval)
        } else {
            elapsed.is_none_or(|e| e >= resend)
        };
        if due {
            InputPacket::write(self.first, &self.events, out);
            self.sent = self
                .sent
                .max(self.events.len().min(InputPacket::MAX_EVENTS));
            self.sent_at = Some(now);
            self.urgent = false;
        }
        due
    }

    /// The host has applied all events before `next`.
    pub fn confirmed(&mut self, next: u32) {
        let count = next.saturating_sub(self.first) as usize;
        // An older or a false confirmation changes nothing.
        if count <= self.sent {
            self.events.drain(..count);
            self.sent -= count;
            self.first += count as u32;
        }
    }
}

fn is_movement(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::MoveTo { .. }
            | InputEvent::MoveBy { .. }
            | InputEvent::PenAt { .. }
            | InputEvent::Touch {
                phase: Phase::Move,
                ..
            }
            | InputEvent::Pad {
                change: PadChange::Triggers { .. } | PadChange::Stick { .. },
                ..
            }
    )
}

/// Whether both are about the same finger, or the same stick or the triggers of the same pad.
fn same_part(old: InputEvent, new: InputEvent) -> bool {
    let part = |event| match event {
        InputEvent::Pad { pad, change } => match change {
            PadChange::Triggers { .. } => Some((pad, 0)),
            PadChange::Stick { right, .. } => Some((pad, 1 + u8::from(right))),
            _ => None,
        },
        InputEvent::Touch { finger, .. } => Some((finger, 3)),
        _ => None,
    };
    part(old).is_some() && part(old) == part(new)
}

fn merge(old: InputEvent, new: InputEvent) -> Option<InputEvent> {
    match (old, new) {
        (InputEvent::MoveTo { .. }, InputEvent::MoveTo { .. }) => Some(new),
        (InputEvent::MoveBy { dx, dy }, InputEvent::MoveBy { dx: x, dy: y }) => {
            Some(InputEvent::MoveBy {
                dx: dx.checked_add(x)?,
                dy: dy.checked_add(y)?,
            })
        }
        _ => None,
    }
}

/// The host's side.
#[derive(Default)]
pub struct Inbox {
    /// All events before this number have been applied.
    pub next: u32,
}

impl Inbox {
    /// Returns the events that are new.
    pub fn accept<'a>(&mut self, packet: &'a InputPacket) -> &'a [InputEvent] {
        // The viewer always repeats from the oldest unconfirmed event, so a gap is a mistake.
        let Some(known) = self.next.checked_sub(packet.first) else {
            return &[];
        };
        let new = packet.events.get(known as usize..).unwrap_or(&[]);
        self.next = self.next.saturating_add(new.len() as u32);
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RTT: Duration = Duration::from_millis(5);

    fn key(scan: u8, down: bool) -> InputEvent {
        InputEvent::Key {
            scan,
            extended: false,
            down,
        }
    }

    #[test]
    fn trembling_sticks_share_packets_but_a_button_goes_at_once() {
        let mut outbox = Outbox::default();
        let start = Instant::now();
        let mut sent = 0;
        let pad = |change| InputEvent::Pad { pad: 0, change };
        for ms in 0..100u64 {
            let (x, right) = (ms as i16, false);
            outbox.push(pad(PadChange::Stick { right, x, y: 0 }));
            let now = start + Duration::from_millis(ms);
            sent += usize::from(outbox.packet(RTT, now, &mut Vec::new()));
        }
        assert_eq!(sent, 25);
        outbox.push(pad(PadChange::Buttons(1)));
        let now = start + Duration::from_millis(100);
        assert!(outbox.packet(RTT, now, &mut Vec::new()));
    }

    #[test]
    fn everything_arrives_once_and_in_order_despite_loss() {
        let (mut outbox, mut inbox) = (Outbox::default(), Inbox::default());
        let mut now = Instant::now();
        let (mut typed, mut applied) = (Vec::new(), Vec::new());
        for step in 0..4000u32 {
            now += Duration::from_millis(1);
            if step < 3000 {
                let event = match step % 3 {
                    0 => InputEvent::MoveBy { dx: 1, dy: -2 },
                    1 => key((step / 3 % 100) as u8, true),
                    _ => key((step / 3 % 100) as u8, false),
                };
                outbox.push(event);
                typed.push(event);
            }
            let mut bytes = Vec::new();
            // Half of all packets and confirmations are lost.
            if outbox.packet(RTT, now, &mut bytes) && step * 7 % 11 < 5 {
                let packet = InputPacket::parse(&bytes).unwrap();
                applied.extend(inbox.accept(&packet));
                if step * 5 % 13 < 7 {
                    outbox.confirmed(inbox.next);
                }
            }
        }
        assert!(outbox.events.is_empty());
        let distance = |events: &[InputEvent]| -> i32 {
            let steps = events.iter().map(|e| match e {
                InputEvent::MoveBy { dx, .. } => i32::from(*dx),
                _ => 0,
            });
            steps.sum()
        };
        assert_eq!(distance(&applied), distance(&typed));
        let keys = |mut events: Vec<InputEvent>| {
            events.retain(|e| matches!(e, InputEvent::Key { .. }));
            events
        };
        assert_eq!(keys(applied), keys(typed));
    }

    #[test]
    fn movements_share_packets_but_keys_go_at_once() {
        let mut outbox = Outbox::default();
        let now = Instant::now();
        let mut out = Vec::new();
        outbox.push(InputEvent::MoveTo { x: 1, y: 1 });
        assert!(outbox.packet(RTT, now, &mut out));
        outbox.push(InputEvent::MoveTo { x: 2, y: 2 });
        assert!(!outbox.packet(RTT, now, &mut out));
        outbox.push(InputEvent::MoveTo { x: 3, y: 3 });
        assert_eq!(outbox.events.len(), 2);
        outbox.push(key(30, true));
        out.clear();
        assert!(outbox.packet(RTT, now, &mut out));
        assert_eq!(InputPacket::parse(&out).unwrap().events.len(), 3);
        // Nothing new, so wait before repeating it.
        assert!(!outbox.packet(RTT, now + RTT, &mut out));
        assert!(outbox.packet(RTT, now + MIN_RESEND, &mut out));
    }

    #[test]
    fn a_long_outage_keeps_keys_and_drops_movements() {
        let mut outbox = Outbox::default();
        let mut now = Instant::now();
        for n in 0..3000 {
            now += Duration::from_millis(1);
            outbox.push(if n % 2 == 0 {
                InputEvent::MoveTo { x: n, y: 0 }
            } else {
                key((n % 100) as u8, n % 4 == 1)
            });
            outbox.packet(RTT, now, &mut Vec::new());
        }
        let is_key = |e: &&InputEvent| matches!(e, InputEvent::Key { .. });
        assert_eq!(outbox.events.iter().filter(is_key).count(), 1500);
        assert!(outbox.events.len() <= 2001);
        // A confirmation of something never sent is ignored.
        outbox.confirmed(2500);
        assert_eq!(outbox.first, 0);
        outbox.confirmed(200);
        assert_eq!(outbox.first, 200);
    }

    fn stick(pad: u8, right: bool, x: i16) -> InputEvent {
        let change = PadChange::Stick { right, x, y: 0 };
        InputEvent::Pad { pad, change }
    }

    fn buttons(bits: u16) -> InputEvent {
        InputEvent::Pad {
            pad: 0,
            change: PadChange::Buttons(bits),
        }
    }

    #[test]
    fn an_outage_costs_no_button_and_keeps_the_last_stick_position() {
        let mut outbox = Outbox::default();
        let mut now = Instant::now();
        for n in 0..5000i16 {
            now += Duration::from_millis(4);
            outbox.push(stick(0, false, n));
            outbox.push(stick(1, false, n));
            outbox.push(stick(0, true, -n));
            if n % 1000 == 0 {
                outbox.push(buttons(n as u16));
            }
            outbox.packet(RTT, now, &mut Vec::new());
        }
        assert!(outbox.events.len() < 300, "{}", outbox.events.len());
        let mut last = outbox.events.iter().rev().take(3).collect::<Vec<_>>();
        last.reverse();
        let expected = [
            stick(0, false, 4999),
            stick(1, false, 4999),
            stick(0, true, -4999),
        ];
        assert_eq!(last, expected.iter().collect::<Vec<_>>());
        let is_button = |e: &&InputEvent| !is_movement(e);
        assert_eq!(outbox.events.iter().filter(is_button).count(), 5);
    }

    #[test]
    fn a_stick_does_not_move_ahead_of_a_button() {
        let mut outbox = Outbox::default();
        for event in [stick(0, false, 1), buttons(1), stick(0, false, 2)] {
            outbox.push(event);
        }
        assert_eq!(outbox.events.len(), 3);
        // What was sent already stays as it is.
        outbox.packet(RTT, Instant::now(), &mut Vec::new());
        outbox.push(stick(0, false, 3));
        assert_eq!(outbox.events.len(), 4);
    }

    #[test]
    fn gaps_and_repeats_are_not_applied() {
        let mut inbox = Inbox::default();
        let packet = |first, count| InputPacket {
            first,
            events: vec![key(1, true); count],
        };
        assert_eq!(inbox.accept(&packet(1, 3)).len(), 0);
        assert_eq!(inbox.accept(&packet(0, 3)).len(), 3);
        assert_eq!(inbox.accept(&packet(0, 3)).len(), 0);
        assert_eq!(inbox.accept(&packet(1, 4)).len(), 2);
        assert_eq!(inbox.next, 5);
    }
}
