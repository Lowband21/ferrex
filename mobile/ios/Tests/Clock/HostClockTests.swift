// Native platform validation is required; Linux host checks do not execute this adapter.
#if canImport(Darwin)
import XCTest
@testable import FerrexFoundation

final class HostClockTests: XCTestCase {
    func testLargeTimebasesAndSleepGap() {
        XCTAssertEqual(HostClock.microseconds(24_000_000, numerator: 125, denominator: 3), 1_000_000)
        XCTAssertEqual(HostClock.microseconds(.max, numerator: 125, denominator: 3), UInt64.max / 24)
        let before = HostClockSample(continuousUS: 1_000, awakeUS: 800, unixMS: 100)
        let after = HostClockSample(continuousUS: 10_000, awakeUS: 1_800, unixMS: 0)
        XCTAssertEqual(after.suspendedUS(since: before), 8_000)
    }
}
#endif
