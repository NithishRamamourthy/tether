//! Turns video packets into frames that can be decoded, in order.
//!
//! Every frame needs the one before it. When one is lost for good, everything up to the next
//! keyframe is useless, so the host is asked for a keyframe and the rest is thrown away.

use proto::fec::Joiner;
use proto::wire::VideoHeader;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long a missing frame may still arrive after a later one did. Packets rarely overtake
/// each other by more, and waiting longer would delay the repair.
const PATIENCE: Duration = Duration::from_millis(5);

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub id: u32,
    pub header: VideoHeader,
    pub data: Vec<u8>,
}

pub struct Assembler {
    joiner: Joiner,
    /// The id that has to come next. Meaningless while broken.
    next: u32,
    /// Only a keyframe newer than this helps. `Some` at the start, when there is no picture.
    broken: Option<u32>,
    /// Complete frames that came early.
    early: BTreeMap<u32, Frame>,
    /// Something up to this id is missing, noticed at this time.
    gap: Option<(u32, Instant)>,
    /// Times that the picture broke, not counting the start.
    pub breaks: u64,
}

impl Default for Assembler {
    fn default() -> Self {
        Self::new()
    }
}

impl Assembler {
    pub fn new() -> Self {
        Self {
            joiner: Joiner::new(),
            next: 1,
            broken: Some(0),
            early: BTreeMap::new(),
            gap: None,
            breaks: 0,
        }
    }

    /// What to ask the host for: a keyframe newer than this one.
    pub fn broken(&self) -> Option<u32> {
        self.broken
    }

    /// Takes one packet and returns the frames that can now be decoded.
    pub fn push(&mut self, payload: &[u8], now: Instant) -> Vec<Frame> {
        let Ok(Some(joined)) = self.joiner.push(payload) else {
            return Vec::new();
        };
        let Ok((header, data)) = VideoHeader::parse(&joined.data) else {
            return Vec::new();
        };
        let frame = Frame {
            id: joined.id,
            header,
            data: data.to_vec(),
        };
        let mut ready = Vec::new();
        let useful_keyframe = frame.header.keyframe
            && match self.broken {
                Some(broken) => frame.id > broken,
                None => frame.id >= self.next,
            };
        if useful_keyframe {
            self.broken = None;
            self.early = self.early.split_off(&frame.id);
            self.next = frame.id + 1;
            ready.push(frame);
        } else if self.broken.is_some() {
            self.missing(frame.id, now);
        } else if frame.id == self.next {
            self.next += 1;
            ready.push(frame);
        } else if frame.id > self.next {
            self.missing(frame.id - 1, now);
            self.early.insert(frame.id, frame);
        }
        while let Some(frame) = self.early.remove(&self.next) {
            self.next += 1;
            ready.push(frame);
        }
        self.check(now);
        ready
    }

    /// The host says that it has sent everything up to `id`. Without this, losing the last
    /// frame before the screen goes still would go unnoticed.
    pub fn sent(&mut self, id: u32, now: Instant) {
        self.missing(id, now);
        self.check(now);
    }

    /// The decoder rejected a frame.
    pub fn rejected(&mut self, id: u32) {
        if self.broken.is_none_or(|broken| broken < id) {
            self.break_at(id.max(self.next.saturating_sub(1)));
        }
    }

    /// Call often, because time alone can turn a gap into a loss.
    pub fn check(&mut self, now: Instant) {
        let Some((id, since)) = self.gap else {
            return;
        };
        let filled = match self.broken {
            Some(broken) => broken >= id,
            None => self.next > id,
        };
        if filled {
            self.gap = None;
            // Frames behind another gap may still be waiting.
            if let Some((&early, _)) = self.early.first_key_value() {
                self.gap = Some((early - 1, now));
            }
        } else if now - since >= PATIENCE {
            self.break_at(id);
        }
    }

    fn missing(&mut self, id: u32, now: Instant) {
        let news = match self.broken {
            Some(broken) => id > broken,
            None => id >= self.next,
        };
        if news {
            let gap = self.gap.get_or_insert((id, now));
            gap.0 = gap.0.max(id);
        }
    }

    fn break_at(&mut self, id: u32) {
        let newest = self.early.last_key_value().map_or(id, |(&early, _)| early);
        if self.broken.is_none() {
            self.breaks += 1;
        }
        self.broken = Some(id.max(newest));
        self.early.clear();
        self.gap = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::fec::Splitter;
    use proto::wire::VideoCodec;

    struct Host(Splitter);

    impl Host {
        /// The packets of one frame, with 10% parity.
        fn frame(&mut self, id: u32, keyframe: bool) -> Vec<Vec<u8>> {
            let header = VideoHeader {
                codec: VideoCodec::Hevc,
                keyframe,
                width: 1,
                height: 1,
                composed: 0,
                captured: 0,
                encoded: 0,
            };
            let mut message = Vec::new();
            header.write(&mut message);
            message.extend(vec![id as u8; 5000]);
            let mut packets = Vec::new();
            self.0
                .split(id, &message, 10, |p| {
                    packets.push(p.to_vec());
                    Ok(())
                })
                .unwrap();
            packets
        }
    }

    fn feed(assembler: &mut Assembler, packets: &[Vec<u8>], now: Instant) -> Vec<u32> {
        let frames = packets.iter().flat_map(|p| assembler.push(p, now));
        frames.map(|f| f.id).collect()
    }

    fn started(host: &mut Host) -> (Assembler, Instant) {
        let (mut assembler, now) = (Assembler::new(), Instant::now());
        assert_eq!(assembler.broken(), Some(0));
        assert_eq!(feed(&mut assembler, &host.frame(1, true), now), [1]);
        assert_eq!(assembler.broken(), None);
        (assembler, now)
    }

    fn host() -> Host {
        Host(Splitter::new())
    }

    #[test]
    fn a_repairable_loss_goes_unnoticed() {
        let mut host = host();
        let (mut assembler, now) = started(&mut host);
        let packets = host.frame(2, false);
        assert_eq!(feed(&mut assembler, &packets[1..], now), [2]);
        assembler.sent(2, now);
        assembler.check(now + PATIENCE);
        assert_eq!((assembler.broken(), assembler.breaks), (None, 0));
    }

    #[test]
    fn overtaking_is_put_right() {
        let mut host = host();
        let (mut assembler, now) = started(&mut host);
        let (two, three, four) = (
            host.frame(2, false),
            host.frame(3, false),
            host.frame(4, false),
        );
        assert_eq!(feed(&mut assembler, &four, now), [0; 0]);
        assert_eq!(feed(&mut assembler, &three, now), [0; 0]);
        let soon = now + PATIENCE / 2;
        assert_eq!(feed(&mut assembler, &two, soon), [2, 3, 4]);
        assembler.check(now + PATIENCE * 2);
        assert_eq!(assembler.broken(), None);
    }

    #[test]
    fn a_lost_frame_asks_for_a_keyframe_and_waits_for_it() {
        let mut host = host();
        let (mut assembler, now) = started(&mut host);
        assert_eq!(feed(&mut assembler, &host.frame(3, false), now), [0; 0]);
        assembler.check(now + PATIENCE);
        assert_eq!((assembler.broken(), assembler.breaks), (Some(3), 1));
        // Frame 2 is too late, and 4 cannot be decoded without it.
        let later = now + PATIENCE;
        assert_eq!(feed(&mut assembler, &host.frame(2, false), later), [0; 0]);
        assert_eq!(feed(&mut assembler, &host.frame(4, false), later), [0; 0]);
        assert_eq!(feed(&mut assembler, &host.frame(5, true), later), [5]);
        assert_eq!(feed(&mut assembler, &host.frame(6, false), later), [6]);
        assert_eq!((assembler.broken(), assembler.breaks), (None, 1));
    }

    /// Losing the keyframe itself must lead to a request for a newer one.
    #[test]
    fn a_lost_keyframe_is_asked_for_again() {
        let mut host = host();
        let (mut assembler, now) = started(&mut host);
        feed(&mut assembler, &host.frame(3, false), now);
        assembler.check(now + PATIENCE);
        let later = now + PATIENCE * 2;
        // The keyframe 4 never arrives, but 5 does.
        feed(&mut assembler, &host.frame(5, false), later);
        assert_eq!(assembler.broken(), Some(3));
        assembler.check(later + PATIENCE);
        assert_eq!(assembler.broken(), Some(5));
        assert_eq!(assembler.breaks, 1);
    }

    #[test]
    fn losing_the_last_frame_is_noticed_through_the_status() {
        let mut host = host();
        let (mut assembler, now) = started(&mut host);
        assembler.sent(2, now);
        assert_eq!(assembler.broken(), None);
        assembler.sent(2, now + PATIENCE);
        assert_eq!(assembler.broken(), Some(2));
    }

    #[test]
    fn a_rejected_frame_breaks_the_picture() {
        let mut host = host();
        let (mut assembler, now) = started(&mut host);
        feed(&mut assembler, &host.frame(2, false), now);
        assembler.rejected(1);
        assert_eq!(assembler.broken(), Some(2));
        assert_eq!(feed(&mut assembler, &host.frame(3, true), now), [3]);
        assembler.rejected(2);
        // Frame 3 came after that and is a keyframe, but it was not decoded on its own merits
        // yet, so asking once more is the safe answer.
        assert_eq!(assembler.broken(), Some(3));
    }

    /// Any order and any loss: what comes out is always decodable, and the picture always
    /// recovers once the host answers.
    #[test]
    fn random_loss_and_order_never_yield_an_undecodable_frame() {
        let mut random = 12345u32;
        let mut next_random = move || {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            random >> 16
        };
        let mut host = host();
        let mut assembler = Assembler::new();
        let mut now = Instant::now();
        let (mut delivered, mut last, mut last_keyframe) = (0, 0, 0);
        for id in 1..3000 {
            now += Duration::from_millis(11);
            assembler.check(now);
            let keyframe = assembler.broken().is_some_and(|b| b >= last_keyframe);
            if keyframe {
                last_keyframe = id;
            }
            let mut packets = host.frame(id, keyframe);
            packets.retain(|_| next_random() % 10 != 0);
            for i in 0..packets.len() {
                let other = next_random() as usize % packets.len();
                packets.swap(i, other);
            }
            for frame in packets.iter().flat_map(|p| assembler.push(p, now)) {
                assert!(frame.header.keyframe || frame.id == last + 1);
                last = frame.id;
                delivered += 1;
            }
            assembler.sent(id, now);
        }
        assert!(delivered > 1500, "{delivered}");
        assert!(assembler.breaks > 50, "{}", assembler.breaks);
    }
}
