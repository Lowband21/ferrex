// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

final class ScopedContentCacheTests: XCTestCase {
    func testAccountSwitchAndExpiredLeaseHideCache() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let cache = ScopedContentCache(directory: root, now: { 100 })
        let alice = ScopedContentCache.Scope(server: "a", account: "alice", contentAccess: "policy-1")
        let bob = ScopedContentCache.Scope(server: "a", account: "bob", contentAccess: "policy-1")
        let first = await cache.activate(scope: alice, validUntilContinuousUS: 200)
        try await cache.write(Data([1]), name: "image", permit: first)
        let second = await cache.activate(scope: bob, validUntilContinuousUS: 200)
        let otherAccount = try await cache.read("image", permit: second)
        XCTAssertNil(otherAccount)
        do { _ = try await cache.read("image", permit: first); XCTFail("old permit accepted") } catch {}
        let expired = await cache.activate(scope: alice, validUntilContinuousUS: 100)
        do { _ = try await cache.read("image", permit: expired); XCTFail("expired lease accepted") } catch {}
        let revised = await cache.activate(scope: .init(server: "a", account: "alice", contentAccess: "policy-2"), validUntilContinuousUS: 200)
        let otherPolicy = try await cache.read("image", permit: revised)
        XCTAssertNil(otherPolicy)
        let relaunched = ScopedContentCache(directory: root, now: { 100 })
        do { _ = try await relaunched.read("image", permit: revised); XCTFail("relaunch retained lease") } catch {}
    }
}
#endif
