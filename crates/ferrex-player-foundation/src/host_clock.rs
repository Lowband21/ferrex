//! Host clocks for the shared presentation core's `Now` (user plan, section
//! 2.5). `ferrex-presentation` reads no clock; hosts read these and pass the
//! values in.

/// Microseconds on the clock that keeps counting through suspend: Linux and
/// Android `CLOCK_BOOTTIME`, Apple `CLOCK_MONOTONIC_RAW` (Mach continuous time).
/// This is the domain of presentation `Now.mono_us` and all host deadlines.
/// Apple Swift HostClock uses the same counter and floors to microseconds.
/// Never persist these deadlines across process launches or send raw host time
/// off-device. Wall time and the awake clock are not deadline substitutes.
pub fn suspend_inclusive_us() -> u64 {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        apple_clock_us(nix::libc::CLOCK_MONOTONIC_RAW)
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let clock = rustix::time::ClockId::Boottime;
        let time = rustix::time::clock_gettime(clock);
        (time.tv_sec as u64)
            .saturating_mul(1_000_000)
            .saturating_add(time.tv_nsec as u64 / 1_000)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    {
        process_clock_us()
    }
}

/// Microseconds on the clock that stops during suspend (Linux
/// `CLOCK_MONOTONIC`, Apple `CLOCK_UPTIME_RAW` / Mach absolute time).
/// Subtract elapsed intervals, not absolute origins, to estimate suspended time.
/// Sequential reads have sampling skew; a tiny positive gap is not sleep proof.
pub fn monotonic_us() -> u64 {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        apple_clock_us(nix::libc::CLOCK_UPTIME_RAW)
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let time =
            rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        (time.tv_sec as u64)
            .saturating_mul(1_000_000)
            .saturating_add(time.tv_nsec as u64 / 1_000)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    {
        // No suspend-exclusive clock is wired here: the gap never grows.
        suspend_inclusive_us()
    }
}

// The safe wrapper preserves this crate's forbid(unsafe_code). Both raw clocks
// are available since iOS 10 / macOS 10.12. Never silently switch clock domains
// on error: doing so could extend a content lease.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn apple_clock_us(clock: nix::libc::clockid_t) -> u64 {
    let time = nix::time::clock_gettime(nix::time::ClockId::from_raw(clock))
        .expect("Apple raw host clock unavailable");
    apple_timespec_us(time.tv_sec(), time.tv_nsec())
}

#[cfg(any(target_os = "macos", target_os = "ios", test))]
fn apple_timespec_us(seconds: i64, nanoseconds: i64) -> u64 {
    assert!(seconds >= 0 && (0..1_000_000_000).contains(&nanoseconds));
    // Floor sub-microsecond precision, saturate rather than wrap a deadline.
    (seconds as u64)
        .saturating_mul(1_000_000)
        .saturating_add(nanoseconds as u64 / 1_000)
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
    target_os = "macos",
    target_os = "ios"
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
        let awake = super::monotonic_us();
        assert!(awake > 0 && super::monotonic_us() >= awake);
    }
}

#[cfg(test)]
mod conversion_tests {
    #[test]
    fn apple_microseconds_floor_and_saturate() {
        use super::apple_timespec_us as us;
        assert_eq!(us(0, 999), 0);
        assert_eq!(us(0, 1_000), 1);
        assert_eq!(us(12, 345_678_999), 12_345_678);
        let seconds = (u64::MAX / 1_000_000) as i64;
        assert_eq!(us(seconds, 551_614_999), u64::MAX - 1);
        assert_eq!(us(seconds, 551_615_000), u64::MAX);
        assert_eq!(us(seconds, 551_616_000), u64::MAX);
        assert_eq!(us(i64::MAX, 999_999_999), u64::MAX);
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
mod apple_tests {
    #[test]
    fn clocks_preserve_native_domains_without_a_process_epoch() {
        for (clock, read) in [
            (
                nix::libc::CLOCK_MONOTONIC_RAW,
                super::suspend_inclusive_us as fn() -> u64,
            ),
            (
                nix::libc::CLOCK_UPTIME_RAW,
                super::monotonic_us as fn() -> u64,
            ),
        ] {
            for _ in 0..100 {
                let before = super::apple_clock_us(clock);
                let value = read();
                let after = super::apple_clock_us(clock);
                assert!(before <= value && value <= after);
            }
        }
    }
}
