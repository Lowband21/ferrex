import Foundation
import XCTest
@testable import FerrexFoundation

final class CatalogVideoInputTests: XCTestCase {
    @MainActor
    func testCatalogVideoReadAheadSeekEOFAndRevokedCache() async throws {
        let bytes = Data([9, 2, 3, 4, 5, 6])[1...]
        let source = CatalogVideoInput(length: 5) { first, last in
            XCTAssertEqual(last, 4)
            return bytes[(Int(first) + 1)...]
        }
        try await Task.detached {
            XCTAssertEqual(try source.read(offset: 3, count: 4), Data([5, 6]))
            XCTAssertEqual(try source.read(offset: 0, count: 1), Data([2]))
            XCTAssertEqual(try source.read(offset: 1, count: 3), Data([3, 4, 5]))
            XCTAssertEqual(try source.read(offset: 5, count: 1), Data())
            source.invalidate()
            XCTAssertThrowsError(try source.read(offset: 1, count: 2)) {
                XCTAssertEqual($0 as? LocalMediaError, .revoked)
            }
        }.value
    }

    @MainActor
    func testCatalogVideoShortRangeFailsAndClosingWakesARead() async {
        let short = CatalogVideoInput(length: 3) { _, _ in Data([0]) }
        let firstFailure = await Task.detached {
            do { _ = try short.read(offset: 0, count: 1); return nil as LocalMediaError? }
            catch { return error as? LocalMediaError }
        }.value
        XCTAssertEqual(firstFailure, .unreachable)
        let (began, notify) = AsyncStream<Void>.makeStream()
        let source = CatalogVideoInput(length: 8) { _, _ in
            notify.yield(())
            try await Task.sleep(for: .seconds(30))
            return Data(count: 8)
        }
        let reader = Task.detached {
            do { _ = try source.read(offset: 0, count: 2); return nil as LocalMediaError? }
            catch { return error as? LocalMediaError }
        }
        for await _ in began { break }
        source.invalidate()
        let failure = await reader.value
        XCTAssertEqual(failure, .revoked)
    }
}
