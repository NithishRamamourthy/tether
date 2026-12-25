//! One connection's media path: receives packets, keeps the host informed.

use crate::assembler::Assembler;
use crate::simulate::{Incoming, Simulation};
use crate::sync::HostClock;
use crate::{Arrived, Result, Viewer, lock};
use media::clock::{self, Ns};
use media::{EncodedFrame, FrameTimes, Size};
use net::media::{MediaReceiver, MediaSender};
use proto::packet::{Kind, MAX_DATAGRAM};
use proto::wire::{Report, Status};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

/// How often the host hears from us when nothing is wrong.
const REPORT_INTERVAL: Duration = Duration::from_millis(25);
const TICK: Duration = Duration::from_millis(2);
/// A decoder that falls this far behind never catches up by itself.
const MAX_WAITING: usize = 30;

pub struct Link {
    sender: MediaSender,
    assembler: Mutex<Assembler>,
    pub clock: Mutex<HostClock>,
    totals: Mutex<Totals>,
    /// When anything authentic last arrived.
    heard: AtomicU64,
    stop: AtomicBool,
}

#[derive(Clone, Copy, Default)]
pub struct Totals {
    pub received: u64,
    pub expected: u64,
    pub bytes: u64,
}

impl Link {
    pub fn new(sender: MediaSender) -> Self {
        Self {
            sender,
            assembler: Mutex::new(Assembler::new()),
            clock: Mutex::default(),
            totals: Mutex::default(),
            heard: AtomicU64::new(clock::now()),
            stop: AtomicBool::new(false),
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    pub fn silence(&self) -> Duration {
        Duration::from_nanos(clock::now().saturating_sub(self.heard.load(Relaxed)))
    }

    pub fn totals(&self) -> Totals {
        *lock(&self.totals)
    }

    pub fn breaks(&self) -> u64 {
        lock(&self.assembler).breaks
    }

    /// The decoder could not use this frame.
    pub fn rejected(&self, id: u64) {
        lock(&self.assembler).rejected(id as u32);
        self.report();
    }

    fn report(&self) {
        let Totals {
            received,
            expected,
            bytes,
        } = self.totals();
        let report = Report {
            time: clock::now(),
            broken: lock(&self.assembler).broken(),
            packets_received: received,
            packets_expected: expected,
            bytes_received: bytes,
            queue_us: lock(&self.clock).queueing.as_micros() as u32,
        };
        let mut payload = Vec::with_capacity(64);
        report.write(&mut payload);
        // Fails only when a key derivation does. The host then falls silent, which ends the link.
        let _ = self.sender.send(Kind::Report, &payload);
    }

    /// Runs beside `receive`, because it must also act when nothing arrives.
    pub fn keep_host_informed(&self) {
        let mut reported: Option<(Instant, Option<u32>)> = None;
        while !self.stop.load(Relaxed) {
            let broken = {
                let mut assembler = lock(&self.assembler);
                assembler.check(Instant::now());
                assembler.broken()
            };
            // Do not let the host wait to hear about a loss.
            if reported.is_none_or(|(at, b)| b != broken || at.elapsed() >= REPORT_INTERVAL) {
                self.report();
                reported = Some((Instant::now(), broken));
            }
            thread::sleep(TICK);
        }
    }

    pub fn receive(
        &self,
        viewer: &Viewer,
        receiver: MediaReceiver,
        simulation: Option<Simulation>,
    ) -> Result<()> {
        let mut incoming = Incoming::new(receiver, simulation)?;
        while !self.stop.load(Relaxed) {
            let Some((kind, sequence, payload)) = incoming.receive()? else {
                continue;
            };
            self.heard.store(clock::now(), Relaxed);
            {
                let mut totals = lock(&self.totals);
                totals.received += 1;
                totals.expected = totals.expected.max(sequence + 1);
                totals.bytes += (payload.len() + MAX_DATAGRAM - proto::packet::MAX_PAYLOAD) as u64;
            }
            match kind {
                Kind::Video => self.video(viewer, payload),
                Kind::Status => {
                    if let Ok(status) = Status::parse(payload) {
                        lock(&self.clock).update(&status, clock::now());
                        lock(&self.assembler).sent(status.last_frame, Instant::now());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn video(&self, viewer: &Viewer, payload: &[u8]) {
        let frames = lock(&self.assembler).push(payload, Instant::now());
        if frames.is_empty() {
            return;
        }
        let received = clock::now();
        for frame in frames {
            let header = frame.header;
            let local = |host: Ns| lock(&self.clock).to_local(host).unwrap_or(0);
            let times = FrameTimes {
                composed: local(header.composed),
                captured: local(header.captured),
                encoded: local(header.encoded),
                ..Default::default()
            };
            let id = u64::from(frame.id);
            if viewer.frames.len() > MAX_WAITING && !header.keyframe {
                // Showing old frames one by one would only keep the delay.
                self.rejected(id);
                return;
            }
            let arrived = Arrived {
                received,
                frame: EncodedFrame {
                    data: frame.data,
                    keyframe: header.keyframe,
                    size: Size {
                        width: header.width.into(),
                        height: header.height.into(),
                    },
                    id,
                    times,
                },
            };
            if header.keyframe {
                viewer.frames.replace(arrived);
            } else {
                viewer.frames.push(arrived);
            }
        }
    }
}
