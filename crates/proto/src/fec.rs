//! Splits frames into packets and rebuilds them when some are lost.
//!
//! A frame becomes N equal data shards plus parity shards, and any N of them restore it. The
//! data shards go out first, so without loss parity adds no delay.
//!
//! Shard header: frame id (4), frame length (4), shard index (2), parity count (2), big endian.
//! The shard size, and from it the data count, follow from the payload's length.

use crate::packet::MAX_PAYLOAD;
use crate::{ProtoError, Result};
use reed_solomon_simd::{ReedSolomonDecoder, ReedSolomonEncoder};
use std::collections::BTreeMap;

const SHARD_HEADER: usize = 12;
/// Reed-Solomon needs an even size.
const MAX_SHARD: usize = (MAX_PAYLOAD - SHARD_HEADER) & !1;
/// Several times the largest keyframe expected; bounds what a peer can make us allocate.
pub const MAX_FRAME: usize = 8 << 20;
/// Frames that may be in progress at once. An older one is given up.
const FRAMES: usize = 8;
/// Parity packets per frame on a lossy network, even for a one-packet frame.
const MIN_PARITY: usize = 2;

fn failed(_: reed_solomon_simd::Error) -> ProtoError {
    ProtoError::Malformed
}

/// Splits outgoing frames.
#[derive(Default)]
pub struct Splitter {
    encoder: Option<ReedSolomonEncoder>,
    payload: Vec<u8>,
}

impl Splitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Passes each packet payload of `frame` to `send`, data first.
    ///
    /// `parity_percent` is relative to the data and rounds up, so any value above zero protects
    /// even a one-packet frame. It is capped at 100. Above 10, which means that packets are being
    /// lost, every frame gets at least two, or small frames would be lost far more often.
    pub fn split(
        &mut self,
        id: u32,
        frame: &[u8],
        parity_percent: u32,
        mut send: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        if frame.is_empty() || frame.len() > MAX_FRAME {
            return Err(ProtoError::Size);
        }
        // A small frame gets small shards instead of padding.
        let size = frame.len().next_multiple_of(2).min(MAX_SHARD);
        let data = frame.len().div_ceil(size);
        let mut parity = (data * parity_percent.min(100) as usize).div_ceil(100);
        if parity_percent > 10 {
            parity = parity.max(MIN_PARITY);
        }

        let mut encoder = if parity == 0 {
            None
        } else if let Some(encoder) = &mut self.encoder {
            encoder.reset(data, parity, size).map_err(failed)?;
            Some(encoder)
        } else {
            let encoder = ReedSolomonEncoder::new(data, parity, size).map_err(failed)?;
            Some(self.encoder.insert(encoder))
        };

        let payload = &mut self.payload;
        let mut emit = |index: usize, shard: &[u8]| {
            payload.clear();
            payload.extend(id.to_be_bytes());
            payload.extend((frame.len() as u32).to_be_bytes());
            payload.extend((index as u16).to_be_bytes());
            payload.extend((parity as u16).to_be_bytes());
            payload.extend(shard);
            payload.resize(SHARD_HEADER + size, 0); // Pads the last data shard.
            send(payload)?;
            Ok::<_, ProtoError>(())
        };
        for (index, shard) in frame.chunks(size).enumerate() {
            emit(index, shard)?;
        }
        if let Some(encoder) = &mut encoder {
            let mut last = [0; MAX_SHARD];
            for shard in frame.chunks(size) {
                let shard = if shard.len() == size {
                    shard
                } else {
                    last[..shard.len()].copy_from_slice(shard);
                    &last[..size]
                };
                encoder.add_original_shard(shard).map_err(failed)?;
            }
            let result = encoder.encode().map_err(failed)?;
            for (index, shard) in result.recovery_iter().enumerate() {
                emit(data + index, shard)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    frame_len: usize,
    size: usize,
    data: usize,
    parity: usize,
}

struct Shard<'a> {
    id: u32,
    index: usize,
    layout: Layout,
    bytes: &'a [u8],
}

impl<'a> Shard<'a> {
    fn parse(payload: &'a [u8]) -> Result<Self> {
        let Some((header, bytes)) = payload.split_first_chunk::<SHARD_HEADER>() else {
            return Err(ProtoError::Malformed);
        };
        let [a, b, c, d, e, f, g, h, i, j, k, l] = *header;
        let frame_len = u32::from_be_bytes([e, f, g, h]) as usize;
        let index = usize::from(u16::from_be_bytes([i, j]));
        let parity = usize::from(u16::from_be_bytes([k, l]));
        let size = bytes.len();
        if frame_len == 0 || frame_len > MAX_FRAME {
            return Err(ProtoError::Size);
        }
        // Exactly the size that `Splitter` picks. Anything else could ask for millions of shards.
        if size != frame_len.next_multiple_of(2).min(MAX_SHARD) {
            return Err(ProtoError::Malformed);
        }
        let data = frame_len.div_ceil(size);
        if parity > data.max(MIN_PARITY) || index >= data + parity {
            return Err(ProtoError::Malformed);
        }
        Ok(Self {
            id: u32::from_be_bytes([a, b, c, d]),
            index,
            layout: Layout {
                frame_len,
                size,
                data,
                parity,
            },
            bytes,
        })
    }
}

struct Partial {
    layout: Layout,
    /// All shards in order. Data comes first, so the frame is the start of this buffer.
    buffer: Vec<u8>,
    present: Vec<bool>,
    count: usize,
}

impl Partial {
    fn new(layout: Layout) -> Self {
        let shards = layout.data + layout.parity;
        Self {
            layout,
            buffer: vec![0; shards * layout.size],
            present: vec![false; shards],
            count: 0,
        }
    }

    fn shard(&self, index: usize) -> &[u8] {
        &self.buffer[index * self.layout.size..][..self.layout.size]
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub id: u32,
    pub data: Vec<u8>,
}

/// Rebuilds incoming frames.
///
/// Frames come out in the order they complete, which may differ from their ids. A frame of
/// which nothing arrived can only be noticed as a gap in the ids.
#[derive(Default)]
pub struct Joiner {
    /// `None` marks a finished frame, whose remaining shards are ignored.
    frames: BTreeMap<u32, Option<Partial>>,
    /// Ids below this are too old.
    oldest: u32,
    given_up: u64,
    decoder: Option<ReedSolomonDecoder>,
}

impl Joiner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Frames that lost too many packets, so far.
    pub fn given_up(&self) -> u64 {
        self.given_up
    }

    /// Takes one packet payload, and returns the frame if this completed it.
    pub fn push(&mut self, payload: &[u8]) -> Result<Option<Frame>> {
        let shard = Shard::parse(payload)?;
        if shard.id < self.oldest {
            return Ok(None);
        }
        let entry = self
            .frames
            .entry(shard.id)
            .or_insert_with(|| Some(Partial::new(shard.layout)));
        let Some(partial) = entry else {
            return Ok(None);
        };
        if partial.layout != shard.layout {
            return Err(ProtoError::Malformed);
        }
        if !partial.present[shard.index] {
            partial.present[shard.index] = true;
            partial.count += 1;
            partial.buffer[shard.index * shard.layout.size..][..shard.layout.size]
                .copy_from_slice(shard.bytes);
        }
        // Any `data` shards are enough, whichever they are.
        let done = if partial.count >= partial.layout.data {
            entry.take()
        } else {
            None
        };
        self.forget_old_frames();
        done.map(|partial| self.finish(shard.id, partial))
            .transpose()
    }

    fn forget_old_frames(&mut self) {
        while self.frames.len() > FRAMES {
            if let Some((id, frame)) = self.frames.pop_first() {
                self.oldest = id.saturating_add(1);
                self.given_up += u64::from(frame.is_some());
            }
        }
    }

    fn finish(&mut self, id: u32, mut partial: Partial) -> Result<Frame> {
        let Layout {
            frame_len,
            size,
            data,
            parity,
        } = partial.layout;
        if partial.present[..data].contains(&false) {
            let decoder = if let Some(decoder) = &mut self.decoder {
                decoder.reset(data, parity, size).map_err(failed)?;
                decoder
            } else {
                let decoder = ReedSolomonDecoder::new(data, parity, size).map_err(failed)?;
                self.decoder.insert(decoder)
            };
            for index in (0..data + parity).filter(|&i| partial.present[i]) {
                if index < data {
                    decoder.add_original_shard(index, partial.shard(index))
                } else {
                    decoder.add_recovery_shard(index - data, partial.shard(index))
                }
                .map_err(failed)?;
            }
            let result = decoder.decode().map_err(failed)?;
            for (index, shard) in result.restored_original_iter() {
                partial.buffer[index * size..][..size].copy_from_slice(shard);
            }
        }
        partial.buffer.truncate(frame_len);
        Ok(Frame {
            id,
            data: partial.buffer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 + i / 251) as u8).collect()
    }

    fn split(id: u32, frame: &[u8], parity: u32) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        Splitter::new()
            .split(id, frame, parity, |p| {
                assert!(p.len() <= MAX_PAYLOAD);
                out.push(p.to_vec());
                Ok(())
            })
            .unwrap();
        out
    }

    fn join(joiner: &mut Joiner, payloads: &[Vec<u8>]) -> Vec<Frame> {
        payloads
            .iter()
            .filter_map(|p| joiner.push(p).unwrap())
            .collect()
    }

    #[test]
    fn whole_frames_of_any_size() {
        for len in [
            1,
            2,
            3,
            MAX_SHARD - 1,
            MAX_SHARD,
            MAX_SHARD + 1,
            73_000,
            MAX_FRAME,
        ] {
            let data = frame(len);
            let frames = join(&mut Joiner::new(), &split(5, &data, 0));
            assert!(frames == [Frame { id: 5, data }], "length {len}");
        }
    }

    #[test]
    fn no_parity_is_needed_without_loss() {
        let data = frame(20 * MAX_SHARD);
        let payloads = split(0, &data, 20);
        assert_eq!(payloads.len(), 24);
        assert_eq!(join(&mut Joiner::new(), &payloads[..20]).len(), 1);
    }

    #[test]
    fn a_burst_as_long_as_the_parity_is_repaired() {
        let data = frame(63 * MAX_SHARD + 77);
        let payloads = split(0, &data, 20);
        let parity = payloads.len() - 64;
        assert_eq!(parity, 13);
        for start in 0..=64 {
            let mut received = payloads.clone();
            received.drain(start..start + parity);
            let frames = join(&mut Joiner::new(), &received);
            assert!(frames.len() == 1 && frames[0].data == data, "burst {start}");
        }
    }

    #[test]
    fn one_loss_too_many_gives_no_frame() {
        let payloads = split(0, &frame(20 * MAX_SHARD), 20);
        assert!(join(&mut Joiner::new(), &payloads[5..]).is_empty());
    }

    #[test]
    fn a_one_packet_frame_survives_losing_its_data() {
        let payloads = split(0, b"tiny", 1);
        assert_eq!(payloads.len(), 2);
        let frames = join(&mut Joiner::new(), &payloads[1..]);
        assert_eq!(frames[0].data, b"tiny");
    }

    #[test]
    fn duplicates_do_not_count_twice() {
        let payloads = split(0, &frame(3 * MAX_SHARD), 0);
        let mut joiner = Joiner::new();
        for _ in 0..5 {
            assert_eq!(joiner.push(&payloads[0]), Ok(None));
        }
        assert_eq!(join(&mut joiner, &payloads).len(), 1);
        assert!(join(&mut joiner, &payloads).is_empty(), "delivered twice");
    }

    #[test]
    fn interleaved_frames() {
        let (a, b) = (frame(3 * MAX_SHARD), frame(2 * MAX_SHARD + 9));
        let (pa, pb) = (split(1, &a, 0), split(2, &b, 0));
        let mixed: Vec<_> = pa.into_iter().zip(pb).flat_map(|(a, b)| [b, a]).collect();
        let frames = join(&mut Joiner::new(), &mixed);
        assert_eq!(frames.iter().map(|f| f.id).collect::<Vec<_>>(), [2, 1]);
        assert!(frames[0].data == b && frames[1].data == a);
    }

    #[test]
    fn old_frames_are_given_up() {
        let mut joiner = Joiner::new();
        let first = split(0, &frame(2 * MAX_SHARD), 0);
        joiner.push(&first[0]).unwrap();
        for id in 1..=FRAMES as u32 {
            join(&mut joiner, &split(id, b"later", 0));
        }
        assert_eq!(joiner.given_up(), 1);
        assert_eq!(joiner.push(&first[1]), Ok(None));
        assert_eq!(joiner.frames.len(), FRAMES);
    }

    #[test]
    fn shards_that_disagree_are_refused() {
        let mut joiner = Joiner::new();
        joiner.push(&split(0, &frame(3 * MAX_SHARD), 0)[0]).unwrap();
        let other = split(0, &frame(4 * MAX_SHARD), 0);
        assert_eq!(joiner.push(&other[1]), Err(ProtoError::Malformed));
    }

    #[test]
    fn tiny_shards_of_a_huge_frame_are_refused() {
        let mut payload = vec![0; SHARD_HEADER + 2];
        payload[4..8].copy_from_slice(&(MAX_FRAME as u32).to_be_bytes());
        assert_eq!(Joiner::new().push(&payload), Err(ProtoError::Malformed));
    }

    #[test]
    fn empty_and_oversized_frames_are_refused() {
        for data in [vec![], vec![0; MAX_FRAME + 1]] {
            let result = Splitter::new().split(0, &data, 0, |_| Ok(()));
            assert_eq!(result, Err(ProtoError::Size));
        }
    }
}
