//! Reception, optionally through a simulated bad network. For testing only.

use crate::Result;
use net::media::MediaReceiver;
use proto::packet::{HEADER_LEN, Kind, TAG_LEN};
use std::collections::VecDeque;
use std::str::FromStr;
use std::time::{Duration, Instant};

/// Also the pace at which a stopped link notices.
const TIMEOUT: Duration = Duration::from_millis(100);
/// The longest queue of the simulated bottleneck. Packets beyond it are lost.
const MAX_QUEUE: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Simulation {
    /// Percent of packets lost at random.
    pub loss: f64,
    /// Zero means no limit.
    pub mbps: f64,
}

impl FromStr for Simulation {
    type Err = String;

    /// Reads `loss=2,mbps=20`.
    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let mut result = Self::default();
        for part in text.split(',') {
            let (key, value) = part.split_once('=').ok_or("expected loss=2,mbps=20")?;
            let value: f64 = value
                .parse()
                .map_err(|_| format!("not a number: {value}"))?;
            match key {
                "loss" if (0.0..=100.0).contains(&value) => result.loss = value,
                "mbps" if value >= 0.0 => result.mbps = value,
                _ => return Err(format!("unknown or out of range: {part}")),
            }
        }
        Ok(result)
    }
}

type Packet = (Kind, u64, Vec<u8>);

pub struct Incoming {
    receiver: MediaReceiver,
    simulation: Option<Simulation>,
    queue: VecDeque<(Instant, Packet)>,
    current: Packet,
    random: u32,
}

impl Incoming {
    pub fn new(receiver: MediaReceiver, simulation: Option<Simulation>) -> Result<Self> {
        let timeout = if simulation.is_some() {
            Duration::ZERO
        } else {
            TIMEOUT
        };
        receiver.set_timeout(timeout)?;
        Ok(Self {
            receiver,
            simulation,
            queue: VecDeque::new(),
            current: (Kind::Video, 0, Vec::new()),
            random: 1,
        })
    }

    /// The next packet's kind, number and contents, or `None` if there was none for a while.
    pub fn receive(&mut self) -> Result<Option<(Kind, u64, &[u8])>> {
        let Some(simulation) = self.simulation else {
            let packet = self.receiver.receive()?;
            return Ok(packet.map(|p| (p.kind, p.sequence, p.payload)));
        };
        let due = |queue: &VecDeque<(Instant, Packet)>| {
            queue.front().is_some_and(|(at, _)| *at <= Instant::now())
        };
        while !due(&self.queue)
            && let Some(packet) = self.receiver.receive()?
        {
            let packet = (packet.kind, packet.sequence, packet.payload.to_vec());
            self.random = self
                .random
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            let lost = f64::from(self.random >> 8) / f64::from(1 << 24) * 100.0 < simulation.loss;
            let now = Instant::now();
            let mut at = now;
            if simulation.mbps > 0.0 {
                let free = self.queue.back().map_or(now, |(at, _)| (*at).max(now));
                let bits = (packet.2.len() + HEADER_LEN + TAG_LEN) as f64 * 8.0;
                at = free + Duration::from_secs_f64(bits / simulation.mbps / 1e6);
            }
            if !lost && at - now < MAX_QUEUE {
                self.queue.push_back((at, packet));
            }
        }
        if !due(&self.queue) {
            std::thread::sleep(Duration::from_micros(200));
            return Ok(None);
        }
        let Some((_, packet)) = self.queue.pop_front() else {
            return Ok(None);
        };
        self.current = packet;
        let (kind, sequence, payload) = &self.current;
        Ok(Some((*kind, *sequence, payload)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_checked() {
        let expected = Simulation {
            loss: 2.0,
            mbps: 20.0,
        };
        assert_eq!("loss=2,mbps=20".parse(), Ok(expected));
        for bad in ["", "loss", "loss=x", "loss=101", "speed=1"] {
            assert!(bad.parse::<Simulation>().is_err(), "{bad}");
        }
    }
}
