import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class NativeAuthorityBoundaryTests: XCTestCase {
    func testRevocationFencesBeforeTransportMediaAndRouteTeardown() async throws {
        var events: [String] = []
        var lease: NativeResourceLifetime?
        let boundary = NativeAuthorityBoundary(invalidateTransport: {
            if let lease { XCTAssertFalse(lease.isCurrent) }
            events.append("transport")
        }, clearMedia: { events.append("media") }, retireRoute: { events.append("route") })
        lease = boundary.bind(until: 100, now: { 10 })
        events.removeAll()
        XCTAssertTrue(try XCTUnwrap(lease).isCurrent)
        boundary.revoke()
        XCTAssertEqual(events, ["transport", "media", "route"])
        XCTAssertThrowsError(try lease?.requireCurrent())
    }

    func testLateUncancellableAcquisitionCannotCrossAccountSwitch() async throws {
        let boundary = NativeAuthorityBoundary(invalidateTransport: {}, clearMedia: {}, retireRoute: {})
        let old = boundary.bind(until: 100, now: { 10 })
        let gate = DelayedAuthorityResult()
        let pending = Task { @MainActor in
            await gate.wait()
            try old.requireCurrent()
            return "old credential installed"
        }
        await gate.started()
        let replacement = boundary.bind(until: 100, now: { 10 })
        await gate.finish()
        do { _ = try await pending.value; XCTFail("late result escaped revocation") } catch {}
        XCTAssertTrue(replacement.isCurrent)
        XCTAssertFalse(old.isCurrent)
    }

    func testExpiredFenceCannotBeRevivedByRenewalAfterRevocation() async {
        let boundary = NativeAuthorityBoundary(invalidateTransport: {}, clearMedia: {}, retireRoute: {})
        let lease = boundary.bind(until: 10, now: { 10 })
        // A delayed deadline timer is not permission to extend a lapsed lease.
        XCTAssertFalse(lease.extend(until: 1_000))
        XCTAssertFalse(lease.isCurrent)
        boundary.revoke()
        lease.extend(until: 1_000)
        XCTAssertFalse(lease.isCurrent)
    }

    func testNestedNotificationRevocationDoesNotReenterTeardown() async {
        var calls = 0
        var boundary: NativeAuthorityBoundary!
        boundary = NativeAuthorityBoundary(invalidateTransport: { calls += 1 }, clearMedia: {
            boundary.revoke(retireConnection: false)
        }, retireRoute: { calls += 10 })
        _ = boundary.bind(until: 100, now: { 10 })
        calls = 0
        boundary.revoke()
        XCTAssertEqual(calls, 11)
    }
}

private actor DelayedAuthorityResult {
    private var waiting: CheckedContinuation<Void, Never>?
    private var ready: CheckedContinuation<Void, Never>?
    func wait() async {
        await withCheckedContinuation { continuation in
            waiting = continuation
            ready?.resume(); ready = nil
        }
    }
    func started() async {
        if waiting != nil { return }
        await withCheckedContinuation { ready = $0 }
    }
    func finish() { waiting?.resume(); waiting = nil }
}
