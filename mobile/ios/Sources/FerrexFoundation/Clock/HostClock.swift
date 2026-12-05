// Native platform validation is required; Linux host checks do not execute this adapter.
#if canImport(Darwin)
import Foundation
import Darwin

/// Host values for existing Now.monoUs/unixMs and ConnectionEvent.resumed.
/// continuousUS is Rust host_clock::suspend_inclusive_us / Now.monoUs; awakeUS
/// is Rust host_clock::monotonic_us. Neither is Unix time. Do not transmit raw
/// host samples. Sequential reads have skew: tiny gaps do not prove sleep.
/// No deadlines survive process relaunch: shared access must be verified anew.
public struct HostClockSample: Sendable {
    public let continuousUS: UInt64
    public let awakeUS: UInt64
    public let unixMS: Int64

    public func suspendedUS(since previous: HostClockSample) -> UInt64 {
        // A reset/out-of-order pair is not evidence of sleep.
        guard continuousUS >= previous.continuousUS, awakeUS >= previous.awakeUS else { return 0 }
        let elapsed = continuousUS - previous.continuousUS
        let awake = awakeUS - previous.awakeUS
        return elapsed > awake ? elapsed - awake : 0
    }
}

public enum HostClock {
    private static let timebase: mach_timebase_info_data_t = {
        var info = mach_timebase_info_data_t()
        precondition(mach_timebase_info(&info) == KERN_SUCCESS && info.denom != 0)
        return info
    }()

    static func microseconds(_ ticks: UInt64, numerator: UInt32, denominator: UInt32) -> UInt64 {
        // Full-width integer conversion avoids floating-point rounding at lease
        // boundaries and overflow on Apple's non-unit timebases.
        precondition(numerator > 0 && denominator > 0, "Invalid Mach timebase")
        let divisor = UInt64(denominator) * 1_000
        let product = ticks.multipliedFullWidth(by: UInt64(numerator))
        guard product.high < divisor else { return .max }
        return divisor.dividingFullWidth(product).quotient
    }

    public static func sample() -> HostClockSample {
        let continuous = mach_continuous_time()
        let awake = mach_absolute_time()
        return HostClockSample(
            continuousUS: microseconds(continuous, numerator: timebase.numer, denominator: timebase.denom),
            awakeUS: microseconds(awake, numerator: timebase.numer, denominator: timebase.denom),
            unixMS: Int64(Date().timeIntervalSince1970 * 1_000))
    }
}
#endif
