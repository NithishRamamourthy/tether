//! One connection's media path: receives packets, keeps the host informed.

use crate::assembler::Assembler;
use crate::assembler::Frame;
use crate::clock::{self, Ns};
use crate::keep_up::KeepUp;
use crate::lock;
use crate::order::Outbox;
use crate::outgoing::SoundPackets;
use crate::simulate::{Incoming, Simulation};
use crate::sync::HostClock;
use net::Result;
use net::media::{MediaReceiver, MediaSender};
use proto::packet::{Kind, MAX_DATAGRAM};
use proto::wire::{AudioPacket, CursorState, InputEvent, Report, Shift, Status};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

/// How often the host hears from us when nothing is wrong.
const REPORT_INTERVAL: Duration = Duration::from_millis(25);
const TICK: Duration = Duration::from_millis(2);
/// A decoder that falls this far behind never catches up by itself.
const MAX_WAITING: usize = 30;

/// Where a link delivers what arrives. Called on the receiving thread, so it must not block.
pub trait Sink {
    /// The next frame to decode. Its last packet arrived at `received`.
    fn frame(&self, frame: Frame, received: Ns);
    /// How many frames wait for the decoder.
    fn waiting(&self) -> usize;
    fn sound(&self, packet: &AudioPacket);
    fn cursor(&self, cursor: CursorState);
}

pub struct Link {
    sender: MediaSender,
    assembler: Mutex<Assembler>,
    pub clock: Mutex<HostClock>,
    totals: Mutex<Totals>,
    /// What happens behind this viewer, if it passes the stream on.
    beyond: Mutex<(Totals, Duration)>,
    /// When anything authentic last arrived.
    heard: AtomicU64,
    stop: AtomicBool,
    paused: AtomicBool,
    input: Mutex<Outbox>,
    keep_up: Mutex<KeepUp>,
    /// The time of the newest status, to ignore ones that were overtaken.
    status_time: AtomicU64,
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
            beyond: Mutex::default(),
            heard: AtomicU64::new(clock::now()),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            input: Mutex::default(),
            keep_up: Mutex::new(KeepUp::new(Instant::now())),
            status_time: AtomicU64::new(0),
        }
    }

    /// Sends a key press or mouse movement to the host.
    pub fn input(&self, event: InputEvent) {
        self.inputs(&[event]);
    }

    /// Sends what belongs together in one packet.
    pub fn inputs(&self, events: &[InputEvent]) {
        {
            let mut input = lock(&self.input);
            for &event in events {
                input.push(event);
            }
        }
        self.send_input();
    }

    fn send_input(&self) {
        if self.paused.load(Relaxed) {
            return;
        }
        let round_trip = lock(&self.clock).round_trip;
        let mut payload = Vec::new();
        // Send while holding the lock, so that packets leave in order.
        let mut input = lock(&self.input);
        if input.packet(round_trip, Instant::now(), &mut payload) {
            let _ = self.sender.send(Kind::Input, &payload);
        }
    }

    /// Sends a slice of this side's microphone.
    pub fn speak(&self, packets: &mut SoundPackets, current: Vec<u8>, time: Ns) {
        if !self.paused.load(Relaxed) {
            packets.send_with(&self.sender, current, time);
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    /// Falls silent, or speaks again. A silent viewer gets no picture and no sound, and nothing
    /// stays held on the host. The connection and a second monitor stay.
    pub fn pause(&self, paused: bool) {
        // The host needs a moment to answer.
        self.heard.store(clock::now(), Relaxed);
        self.paused.store(paused, Relaxed);
    }

    pub fn is_over(&self) -> bool {
        self.stop.load(Relaxed)
    }

    pub fn silence(&self) -> Duration {
        if self.paused.load(Relaxed) {
            return Duration::ZERO;
        }
        Duration::from_nanos(clock::now().saturating_sub(self.heard.load(Relaxed)))
    }

    pub fn totals(&self) -> Totals {
        *lock(&self.totals)
    }

    pub fn breaks(&self) -> u64 {
        lock(&self.assembler).breaks
    }

    /// For a viewer that passes the stream on: what arrived at its end so far, and how long packets
    /// wait on the way there. The host then adjusts to that network as well.
    pub fn beyond(&self, totals: Totals, queueing: Duration) {
        *lock(&self.beyond) = (totals, queueing);
    }

    /// The decoder could not use this frame.
    pub fn rejected(&self, id: u64) {
        lock(&self.assembler).rejected(id as u32);
        self.report();
    }

    /// Asks the host to capture a little later or earlier. If it is lost, the next one will do.
    pub fn shift(&self, nanoseconds: i64) {
        let Ok(shift) = i32::try_from(nanoseconds) else {
            return;
        };
        let mut payload = Vec::with_capacity(4);
        Shift(shift).write(&mut payload);
        let _ = self.sender.send(Kind::Shift, &payload);
    }

    fn report(&self) {
        let Totals {
            received,
            expected,
            bytes,
        } = self.totals();
        let (beyond, queueing) = *lock(&self.beyond);
        let report = Report {
            time: clock::now(),
            broken: lock(&self.assembler).broken(),
            packets_received: received + beyond.received,
            packets_expected: expected + beyond.expected,
            bytes_received: bytes,
            queue_us: lock(&self.clock).queueing.max(queueing).as_micros() as u32,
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
            if self.paused.load(Relaxed) {
                thread::sleep(TICK);
                continue;
            }
            self.send_input();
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
        sink: &impl Sink,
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
                Kind::Video => self.video(sink, payload),
                Kind::Audio => {
                    if let Ok(packet) = AudioPacket::parse(payload) {
                        sink.sound(&packet);
                    }
                }
                Kind::Status => {
                    if let Ok(status) = Status::parse(payload) {
                        lock(&self.clock).update(&status, clock::now());
                        lock(&self.assembler).sent(status.last_frame, Instant::now());
                        lock(&self.input).confirmed(status.next_input);
                        if status.time >= self.status_time.swap(status.time, Relaxed) {
                            sink.cursor(status.cursor);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn video(&self, sink: &impl Sink, payload: &[u8]) {
        let frames = lock(&self.assembler).push(payload, Instant::now());
        if frames.is_empty() {
            return;
        }
        let received = clock::now();
        for frame in frames {
            if let Some(limit) = lock(&self.keep_up).arrived(sink.waiting(), Instant::now()) {
                let _ = self.sender.send(Kind::Limit, &[limit]);
            }
            if sink.waiting() > MAX_WAITING && !frame.header.keyframe {
                // Showing old frames one by one would only keep the delay.
                self.rejected(frame.id.into());
                return;
            }
            sink.frame(frame, received);
        }
    }

    /// Converts a host time to ours. Zero if that is not possible yet.
    pub fn local(&self, host: Ns) -> Ns {
        lock(&self.clock).to_local(host).unwrap_or(0)
    }
}
