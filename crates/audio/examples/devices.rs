//! Runs sound through the real devices of this machine: played, recorded, compressed, buffered
//! and played again, but muted. The tone is far too quiet to hear.

use audio::{Sound, capture, playback};
use media::Result;
use media::clock::{self, Ns};
use media::opus::Encoder;
use proto::wire::AudioPacket;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const LOUDNESS: f32 = 0.0005;

fn main() -> Result<()> {
    let seconds: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    let stop = AtomicBool::new(false);
    let sound = Mutex::new(audio::sound()?);
    let slices = AtomicU64::new(0);
    let newest = AtomicU64::new(0);
    let peak = Mutex::new(0.0f32);
    let lock = |m| -> std::sync::MutexGuard<'_, Sound> {
        Mutex::lock(m).unwrap_or_else(PoisonError::into_inner)
    };
    let stopping = || stop.load(Relaxed);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut n = 0u64;
            playback::run(
                stopping,
                |out| {
                    for sample in out {
                        let tone = (n as f32 * 0.0576).sin() * LOUDNESS;
                        *sample = [tone; 2];
                        n = (n + 1) % 480_000;
                    }
                },
                |_| println!("playing fails"),
            );
        });
        scope.spawn(|| {
            let Ok(mut encoder) = Encoder::new() else {
                return;
            };
            let mut previous = Vec::new();
            capture::run(
                stopping,
                |slice, time: Ns| {
                    let Ok(current) = encoder.encode(slice) else {
                        return;
                    };
                    let number = slices.fetch_add(1, Relaxed) as u32;
                    newest.store(time, Relaxed);
                    lock(&sound).push(&AudioPacket {
                        number,
                        time,
                        current: &current,
                        previous: &previous,
                    });
                    previous = current;
                },
                |_| println!("there is a problem"),
            );
        });
        scope.spawn(|| {
            playback::run(
                stopping,
                |out| {
                    lock(&sound).pull(out);
                    let loudest = out.iter().map(|s| s[0].abs()).fold(0.0, f32::max);
                    let mut peak = peak.lock().unwrap_or_else(PoisonError::into_inner);
                    *peak = peak.max(loudest);
                    out.fill([0.0; 2]);
                },
                |_| println!("playing fails"),
            );
        });
        for _ in 0..seconds.div_ceil(2) {
            std::thread::sleep(Duration::from_secs(2));
            let sound = lock(&sound);
            println!(
                "{} slices, newest {:.1} ms ago, {:.1} ms waiting, {} gaps, {} lost, peak {:.5}",
                slices.load(Relaxed),
                (clock::now() - newest.load(Relaxed)) as f64 / 1e6,
                sound.level_ms(),
                sound.gaps(),
                sound.lost,
                peak.lock().unwrap_or_else(PoisonError::into_inner),
            );
        }
        stop.store(true, Relaxed);
    });
    Ok(())
}
