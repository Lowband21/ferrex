// Native platform validation is required; Linux host checks do not execute this adapter.
#if canImport(Darwin)
import Darwin
import XCTest
@testable import FerrexFoundation

final class HostClockTests: XCTestCase {
    func testMicrosecondPrecisionAndSaturation() {
        XCTAssertEqual(HostClock.microseconds(24_000_000, numerator: 125, denominator: 3), 1_000_000)
        XCTAssertEqual(HostClock.microseconds(.max, numerator: 125, denominator: 3), UInt64.max / 24)
        XCTAssertEqual(HostClock.microseconds(999, numerator: 1, denominator: 1), 0)
        XCTAssertEqual(HostClock.microseconds(1_000, numerator: 1, denominator: 1), 1)
        // Product overflows UInt64, but the final quotient does not.
        XCTAssertEqual(HostClock.microseconds(.max, numerator: .max, denominator: .max), UInt64.max / 1_000)
        XCTAssertEqual(HostClock.microseconds(.max, numerator: 1_001, denominator: 1), .max)
        XCTAssertEqual(HostClock.microseconds(.max - 1, numerator: 1_000, denominator: 1), .max - 1)
    }

    func testSleepGapUsesIntervalsAndIgnoresWallTime() {
        let before = HostClockSample(continuousUS: 1_000, awakeUS: 800, unixMS: 100)
        let after = HostClockSample(continuousUS: 10_000, awakeUS: 1_800, unixMS: 0)
        XCTAssertEqual(after.suspendedUS(since: before), 8_000)
        XCTAssertEqual(before.suspendedUS(since: after), 0)
        XCTAssertEqual(HostClockSample(continuousUS: 2_000, awakeUS: 1_801, unixMS: .max)
            .suspendedUS(since: before), 0) // sampling skew clamps, never underflows
        XCTAssertEqual(HostClockSample(continuousUS: 2_000, awakeUS: 799, unixMS: 0)
            .suspendedUS(since: before), 0) // a reset must not invent a sleep interval
    }

    private func rawMicroseconds(_ clock: clockid_t) throws -> UInt64 {
        var time = timespec()
        guard clock_gettime(clock, &time) == 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
        return UInt64(time.tv_sec) * 1_000_000 + UInt64(time.tv_nsec) / 1_000
    }

    func testNativeSamplesMatchRustRawClockDomains() throws {
        // Rust uses these exact clock_gettime IDs through nix. Bracket each
        // Mach sample instead of imposing a flaky latency tolerance.
        for _ in 0..<100 {
            let continuousBefore = try rawMicroseconds(CLOCK_MONOTONIC_RAW)
            let awakeBefore = try rawMicroseconds(CLOCK_UPTIME_RAW)
            let sample = HostClock.sample()
            let awakeAfter = try rawMicroseconds(CLOCK_UPTIME_RAW)
            let continuousAfter = try rawMicroseconds(CLOCK_MONOTONIC_RAW)
            XCTAssertGreaterThanOrEqual(sample.continuousUS, continuousBefore)
            XCTAssertLessThanOrEqual(sample.continuousUS, continuousAfter)
            XCTAssertGreaterThanOrEqual(sample.awakeUS, awakeBefore)
            XCTAssertLessThanOrEqual(sample.awakeUS, awakeAfter)
        }
    }

    #if os(iOS)
    @MainActor
    func testCacheRejectsDeadlineFromRustContinuousDomain() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let cache = ScopedContentCache(directory: directory)
        let deadline = try rawMicroseconds(CLOCK_MONOTONIC_RAW)
        let permit = await cache.activate(
            scope: .init(server: "clock-test", account: "clock-test", contentAccess: "clock-test"),
            validUntilContinuousUS: deadline)
        do {
            _ = try await cache.read("expired", permit: permit)
            XCTFail("An expired continuous-domain permit must be rejected, not treated as a cache miss")
        } catch ScopedContentCache.Failure.unavailable {
            // Equality and later instants are expired, without waiting for a timer.
        }
    }
    #endif

    func testNativeClockMonotonicity() {
        var previous = HostClock.sample()
        for _ in 0..<100 {
            let next = HostClock.sample()
            XCTAssertGreaterThanOrEqual(next.continuousUS, previous.continuousUS)
            XCTAssertGreaterThanOrEqual(next.awakeUS, previous.awakeUS)
            previous = next
        }
    }
}
#endif
