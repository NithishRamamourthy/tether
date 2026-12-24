//! Random and mutated input for every parser, and random loss for the whole path.

#![allow(clippy::unwrap_used)] // Test helpers outside #[test] functions.

use proptest::prelude::*;
use proto::fec::{Joiner, Splitter};
use proto::packet::{Kind, MAX_DATAGRAM, MAX_PAYLOAD, Opener, Sealer, Secret};
use std::time::{Duration, Instant};

fn payloads(id: u32, frame: &[u8], parity: u32) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    Splitter::new()
        .split(id, frame, parity, |p| {
            out.push(p.to_vec());
            Ok(())
        })
        .unwrap();
    out
}

proptest! {
    #[test]
    fn opener_survives_any_bytes(mut bytes in prop::collection::vec(any::<u8>(), 0..MAX_DATAGRAM + 50)) {
        prop_assert!(Opener::new(Secret::new(&[1; 32])).open(&mut bytes).is_err());
    }

    #[test]
    fn joiner_survives_any_bytes(all in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..64), 0..40)) {
        let mut joiner = Joiner::new();
        for bytes in &all {
            let _ = joiner.push(bytes);
        }
    }

    /// Sealed, lost, duplicated and shuffled packets give back the frame, or nothing.
    #[test]
    fn whole_path_with_loss(
        frame in prop::collection::vec(any::<u8>(), 1..60_000),
        parity in 0u32..=100,
        fate in prop::collection::vec((0u8..100, any::<u32>()), 160),
        loss in 0u8..40,
    ) {
        let secret = [3; 32];
        let mut sealer = Sealer::new(Secret::new(&secret)).unwrap();
        let mut opener = Opener::new(Secret::new(&secret));
        let all = payloads(9, &frame, parity);
        let needed = payloads(9, &frame, 0).len();
        let mut sent = Vec::new();
        for (payload, (roll, order)) in all.iter().zip(&fate) {
            let mut datagram = Vec::new();
            sealer.seal(Kind::Video, payload, &mut datagram).unwrap();
            if *roll >= loss {
                sent.push((*order, datagram.clone()));
                sent.push((order.wrapping_mul(7), datagram));
            }
        }
        let arrived = sent.len() / 2;
        sent.sort_by_key(|(order, _)| *order);

        let mut joiner = Joiner::new();
        let mut frames = Vec::new();
        for (_, mut datagram) in sent {
            if let Ok(opened) = opener.open(&mut datagram) {
                frames.extend(joiner.push(opened.payload).unwrap());
            }
        }
        prop_assert_eq!(frames.len(), usize::from(arrived >= needed));
        for f in frames {
            prop_assert!(f.id == 9 && f.data == frame);
        }
    }
}

/// Mutates valid input for a while. Unlike a coverage-guided fuzzer it does not learn, but it
/// needs no nightly toolchain. Seconds are taken from FUZZ_SECONDS.
///
/// `cargo test --release -p proto --test fuzz long_run -- --ignored --nocapture`
#[test]
#[ignore = "takes a minute"]
fn long_run() {
    let seconds = std::env::var("FUZZ_SECONDS").map_or(60, |s| s.parse().unwrap());
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize
    };
    let interesting = [0u8, 1, 2, 3, 0x7f, 0x80, 0xfe, 0xff];
    let mut sealer = Sealer::new(Secret::new(&[1; 32])).unwrap();
    let mut opener = Opener::new(Secret::new(&[1; 32]));
    let (mut joiner, mut runs, mut accepted) = (Joiner::new(), 0u64, 0u64);
    let mut clean = Joiner::new();
    let mut id = 0;
    while Instant::now() < end {
        let len = [1 + random() % 40, 1 + random() % 9_000][random() % 2];
        let frame: Vec<u8> = (0..len).map(|_| random() as u8).collect();
        let mut complete = 0;
        for payload in payloads(id, &frame, (random() % 101) as u32) {
            let mut mutate = |bytes: &mut Vec<u8>, header: usize| {
                for _ in 0..random() % 4 {
                    // Mostly the header, where all the decisions are made.
                    let span = if random() % 4 == 0 {
                        bytes.len()
                    } else {
                        header.min(bytes.len())
                    };
                    if span == 0 {
                        continue;
                    }
                    let at = random() % span;
                    match random() % 4 {
                        0 => bytes[at] ^= 1 << (random() % 8),
                        1 => bytes[at] = interesting[random() % interesting.len()],
                        2 => bytes.truncate(at),
                        _ => bytes.insert(at, random() as u8),
                    }
                }
            };
            let mut bad = payload.clone();
            mutate(&mut bad, 12);
            accepted += u64::from(joiner.push(&bad).is_ok());
            complete += usize::from(
                clean
                    .push(&payload)
                    .unwrap()
                    .is_some_and(|f| f.data == frame),
            );

            let mut datagram = Vec::new();
            sealer
                .seal(
                    Kind::Video,
                    &payload[..payload.len().min(MAX_PAYLOAD)],
                    &mut datagram,
                )
                .unwrap();
            let mut forged = datagram.clone();
            mutate(&mut forged, 10);
            if forged != datagram {
                assert!(opener.open(&mut forged).is_err(), "a forgery was accepted");
            }
            assert!(
                opener.open(&mut datagram).is_ok(),
                "a real packet was blocked"
            );
            runs += 2;
        }
        assert_eq!(complete, 1, "a good frame was not rebuilt");
        id = if random() % 1000 == 0 { 0 } else { id + 1 };
        if id == 0 {
            joiner = Joiner::new();
            clean = Joiner::new();
        }
    }
    println!("{runs} inputs, {accepted} shard payloads parsed as valid");
}

/// Cost of one typical and one large frame, with a fifth of the packets lost.
#[test]
#[ignore = "a measurement; run in release"]
fn cost_per_frame() {
    for (name, len) in [("typical, 73 kB", 73_000), ("keyframe, 1.2 MB", 1_200_000)] {
        let frame: Vec<u8> = (0..len).map(|i| (i * 31) as u8).collect();
        let mut sealer = Sealer::new(Secret::new(&[1; 32])).unwrap();
        let mut opener = Opener::new(Secret::new(&[1; 32]));
        let (mut splitter, mut joiner) = (Splitter::new(), Joiner::new());
        let (mut send, mut receive) = (Vec::new(), Vec::new());
        for id in 0..200 {
            let mut datagrams = Vec::new();
            let start = Instant::now();
            splitter
                .split(id, &frame, 25, |p| {
                    let mut datagram = Vec::with_capacity(MAX_DATAGRAM);
                    sealer.seal(Kind::Video, p, &mut datagram)?;
                    datagrams.push(datagram);
                    Ok(())
                })
                .unwrap();
            send.push(start.elapsed());
            let lost = datagrams.len() / 5;
            let start = Instant::now();
            let done = datagrams[lost..]
                .iter_mut()
                .filter_map(|d| joiner.push(opener.open(d).unwrap().payload).unwrap())
                .count();
            receive.push(start.elapsed());
            assert_eq!(done, 1);
        }
        send.sort();
        receive.sort();
        println!(
            "{name}: send p50 {:?} p95 {:?}, receive and repair p50 {:?} p95 {:?}",
            send[100], send[190], receive[100], receive[190]
        );
    }
}
