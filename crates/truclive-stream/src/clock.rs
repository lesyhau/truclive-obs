//! QueryPerformanceCounter in nanoseconds, computed exactly as libobs's `os_gettime_ns` does on Windows
//! (`util_mul_div64(qpc, 1000000000, freq)`: a 128-bit product, truncating division).

use core::sync::atomic::{AtomicI64, Ordering};

use crate::sys;

static FREQ: AtomicI64 = AtomicI64::new(0);

fn frequency() -> i64 {
    let f = FREQ.load(Ordering::Relaxed);
    if f != 0 {
        return f;
    }
    let mut f = 0i64;
    // SAFETY: plain out-parameter. Cannot fail on Windows XP and later.
    unsafe { sys::QueryPerformanceFrequency(&mut f) };
    let f = f.max(1);
    FREQ.store(f, Ordering::Relaxed);
    f
}

/// Converts a raw QueryPerformanceCounter value to nanoseconds.
pub fn qpc_to_ns(qpc: i64) -> i64 {
    mul_div(qpc, 1_000_000_000, frequency())
}

/// The current QueryPerformanceCounter time in nanoseconds: the clock of OBS's `os_gettime_ns`.
pub fn qpc_ns() -> i64 {
    let mut c = 0i64;
    // SAFETY: plain out-parameter.
    unsafe { sys::QueryPerformanceCounter(&mut c) };
    qpc_to_ns(c)
}

#[inline]
pub(crate) fn mul_div(num: i64, mul: i64, div: i64) -> i64 {
    ((num as u64 as u128 * mul as u64 as u128) / div as u64 as u128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mul_div_matches_udiv128_truncation() {
        // A 10 MHz counter after 30 days of uptime: the product overflows 64 bits.
        let qpc = 10_000_000i64 * 86_400 * 30;
        assert_eq!(mul_div(qpc, 1_000_000_000, 10_000_000), 86_400 * 30 * 1_000_000_000);
        assert_eq!(mul_div(7, 1_000_000_000, 3), 2_333_333_333);
    }

    #[test]
    fn clock_is_monotonic_and_in_nanoseconds() {
        let a = qpc_ns();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = qpc_ns();
        assert!(b > a);
        let d = b - a;
        assert!((15_000_000..2_000_000_000).contains(&d), "20 ms sleep measured as {d} ns");
    }
}
