//! One monotonic clock for every timestamp: QueryPerformanceCounter in nanoseconds.

use std::sync::OnceLock;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// Nanoseconds on the QPC timeline. Zero means "not recorded".
pub type Ns = u64;

fn frequency() -> u64 {
    static FREQUENCY: OnceLock<u64> = OnceLock::new();
    *FREQUENCY.get_or_init(|| {
        let mut ticks = 0i64;
        // SAFETY: the pointer is a valid local; the call cannot fail on Windows XP or later.
        let _ = unsafe { QueryPerformanceFrequency(&mut ticks) };
        (ticks as u64).max(1)
    })
}

/// Converts raw QPC ticks, such as DXGI's `LastPresentTime`, to nanoseconds.
pub fn from_qpc(ticks: i64) -> Ns {
    (ticks.max(0) as u128 * 1_000_000_000 / frequency() as u128) as Ns
}

pub fn now() -> Ns {
    let mut ticks = 0i64;
    // SAFETY: the pointer is a valid local; the call cannot fail on Windows XP or later.
    let _ = unsafe { QueryPerformanceCounter(&mut ticks) };
    from_qpc(ticks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_second_of_ticks_is_a_billion_ns() {
        assert_eq!(from_qpc(frequency() as i64), 1_000_000_000);
    }

    #[test]
    fn clock_moves_forward() {
        let start = now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let elapsed = now() - start;
        assert!(elapsed >= 4_000_000, "elapsed {elapsed} ns");
    }

    #[test]
    fn negative_ticks_become_unset() {
        assert_eq!(from_qpc(-1), 0);
    }
}
