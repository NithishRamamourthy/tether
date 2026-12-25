//! One monotonic clock for every timestamp, in nanoseconds: QueryPerformanceCounter on Windows.

#[cfg(windows)]
pub use qpc::{from_qpc, now};

/// Nanoseconds on this device's timeline. Zero means "not recorded".
pub type Ns = u64;

/// Since the first call. Starts at one second, because zero means something else.
#[cfg(not(windows))]
pub fn now() -> Ns {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    1_000_000_000 + start.elapsed().as_nanos() as Ns
}

#[cfg(windows)]
mod qpc {
    use super::Ns;
    use std::sync::OnceLock;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

    pub fn frequency() -> u64 {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn one_second_of_ticks_is_a_billion_ns() {
        assert_eq!(from_qpc(qpc::frequency() as i64), 1_000_000_000);
    }

    #[test]
    fn clock_moves_forward() {
        let start = now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let elapsed = now() - start;
        assert!(elapsed >= 4_000_000, "elapsed {elapsed} ns");
    }

    #[cfg(windows)]
    #[test]
    fn negative_ticks_become_unset() {
        assert_eq!(from_qpc(-1), 0);
    }
}
