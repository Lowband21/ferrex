//! Host clocks for the shared presentation core's `Now` (user plan, section
//! 2.5). `ferrex-presentation` reads no clock; hosts read these and pass the
//! values in.

/// Microseconds on the clock that keeps counting through suspend: Linux and
/// Android `CLOCK_BOOTTIME`, and macOS `CLOCK_MONOTONIC` (which, unlike
/// Linux's, counts sleep). The standard library's `Instant` is Linux
/// `CLOCK_MONOTONIC`, which stops during suspend, so a deadline measured on it
/// outlives a suspend.
pub fn suspend_inclusive_us() -> u64 {
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos"
    ))]
    {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let clock = rustix::time::ClockId::Boottime;
        #[cfg(target_os = "macos")]
        let clock = rustix::time::ClockId::Monotonic;
        let time = rustix::time::clock_gettime(clock);
        (time.tv_sec as u64)
            .saturating_mul(1_000_000)
            .saturating_add(time.tv_nsec as u64 / 1_000)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos"
    )))]
    {
        process_clock_us()
    }
}

/// Microseconds on the clock that stops during suspend (Linux
/// `CLOCK_MONOTONIC`). Only the gap between this and
/// [`suspend_inclusive_us`] means anything: it grows by the time suspended.
pub fn monotonic_us() -> u64 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let time =
            rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        (time.tv_sec as u64)
            .saturating_mul(1_000_000)
            .saturating_add(time.tv_nsec as u64 / 1_000)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        // No suspend-exclusive clock is wired here: the gap never grows.
        suspend_inclusive_us()
    }
}

/// Wall-clock Unix milliseconds, for display and legacy expiry only.
pub fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// Monotonic microseconds since first use. This does not count suspend; it is
/// the fallback where no suspend-inclusive clock is wired (no shipped target).
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos"
)))]
fn process_clock_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> =
        std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_micros() as u64
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_suspend_inclusive_clock_never_runs_backwards() {
        let first = super::suspend_inclusive_us();
        let second = super::suspend_inclusive_us();
        assert!(first > 0 && second >= first);
    }
}
