//! The viewer's side: packets in, sound out.

use crate::clock::Ns;
pub use crate::jitter::Buffer;
use crate::jitter::Jitter;
use crate::{SLICE_FRAMES, Sample};
use proto::wire::AudioPacket;

const SLICE_TIME: Ns = 5_000_000;
/// With more missing than this, it is a new beginning.
const MAX_MISSING: u32 = 20;

/// Turns one packet into interleaved samples. `None` if it is damaged.
pub type Decode = Box<dyn FnMut(&[u8]) -> Option<Vec<f32>> + Send>;

pub struct Sound {
    decoder: Decode,
    jitter: Jitter,
    /// The number and capture time of the newest slice.
    newest: Option<(u32, Ns)>,
    pub lost: u64,
}

impl Sound {
    pub fn new(decoder: Decode) -> Self {
        Self {
            decoder,
            jitter: Jitter::default(),
            newest: None,
            lost: 0,
        }
    }

    /// Forgets the numbering, because a new connection starts its own.
    pub fn new_connection(&mut self) {
        self.newest = None;
    }

    pub fn push(&mut self, packet: &AudioPacket) {
        let missing = match self.newest {
            None => 0,
            Some((newest, _)) => match packet.number.wrapping_sub(newest) {
                0 => return,
                // It was overtaken, and the overtaking packet had a copy of it.
                n if n > u32::MAX / 2 => return,
                n => n - 1,
            },
        };
        if self.jitter.take_ran_dry()
            && let Some((_, time)) = self.newest
        {
            // The host sends nothing while it is silent. That is no fault of the network.
            let expected = time + SLICE_TIME * Ns::from(missing + 1);
            if packet.time < expected + 4 * SLICE_TIME {
                self.jitter.was_late();
            }
        }
        if (1..=MAX_MISSING).contains(&missing) {
            let copy = !packet.previous.is_empty();
            let gone = missing - u32::from(copy);
            self.lost += u64::from(gone);
            // Silence of the right length, so that the delay does not change.
            self.jitter
                .push(std::iter::repeat_n([0.0; 2], gone as usize * SLICE_FRAMES));
            if copy {
                self.decode(packet.previous);
            }
        }
        self.decode(packet.current);
        self.newest = Some((packet.number, packet.time));
    }

    fn decode(&mut self, data: &[u8]) {
        match (self.decoder)(data) {
            Some(samples) => self.jitter.push(samples.as_chunks::<2>().0.iter().copied()),
            None => self
                .jitter
                .push(std::iter::repeat_n([0.0; 2], SLICE_FRAMES)),
        }
    }

    /// Adds sound that needs no decoder and comes without gaps.
    pub fn add(&mut self, samples: &[Sample]) {
        self.jitter.take_ran_dry();
        self.jitter.push(samples.iter().copied());
    }

    pub fn set_buffer(&mut self, buffer: Buffer) {
        self.jitter.buffer = buffer;
    }

    pub fn pull(&mut self, out: &mut [Sample]) {
        self.jitter.pull(out);
    }

    /// How much sound waits, in milliseconds.
    pub fn level_ms(&self) -> f64 {
        self.jitter.level_ms()
    }

    /// Times that sound stopped because the next packet was late.
    pub fn gaps(&self) -> u64 {
        self.jitter.gaps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound() -> Sound {
        Sound::new(Box::new(|_| Some(vec![0.2; SLICE_FRAMES * 2])))
    }

    #[test]
    fn single_losses_are_repaired_and_order_does_not_matter() {
        let slices = vec![[1u8; 80]; 60];
        let packet = |n: usize| AudioPacket {
            number: n as u32,
            time: n as Ns * SLICE_TIME,
            current: &slices[n],
            previous: if n == 0 { &[] } else { &slices[n - 1] },
        };
        let mut sound = sound();
        // 3 is lost, 8 comes after 9, 12 comes twice, and 20 and 21 are both lost.
        for n in [
            0, 1, 2, 4, 5, 6, 7, 9, 8, 10, 11, 12, 12, 13, 14, 15, 16, 17, 18, 19, 22,
        ] {
            sound.push(&packet(n));
        }
        assert_eq!(sound.lost, 1);
        assert_eq!(sound.level_ms(), 23.0 * 5.0);
        sound.new_connection();
        sound.push(&packet(0));
        assert_eq!(sound.level_ms(), 24.0 * 5.0);
    }

    #[test]
    fn silence_on_the_host_is_not_lateness() {
        let data = [1u8; 80];
        let mut sound = sound();
        let mut out = [[0.0; 2]; 480];
        let mut play = |sound: &mut Sound, numbers: std::ops::Range<u32>, start: Ns| {
            for number in numbers.clone() {
                sound.push(&AudioPacket {
                    number,
                    time: start + Ns::from(number - numbers.start) * SLICE_TIME,
                    current: &data,
                    previous: &data,
                });
            }
            for _ in 0..20 {
                sound.pull(&mut out);
            }
        };
        play(&mut sound, 0..10, 1_000_000_000);
        play(&mut sound, 10..20, 9_000_000_000);
        assert_eq!(sound.gaps(), 0);
        play(&mut sound, 20..30, 9_050_000_000);
        assert_eq!(sound.gaps(), 1);
    }
}
