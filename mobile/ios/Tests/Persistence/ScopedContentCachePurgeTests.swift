// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

final class ScopedContentCachePurgeTests: XCTestCase {
    func testPurgeRemovesOnlyTheNamedServerOrAccount() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let cache = ScopedContentCache(directory: root, now: { 100 })
        let scopes = [
            ScopedContentCache.Scope(server: "server-A", account: "alice", contentAccess: "policy-1"),
            ScopedContentCache.Scope(server: "server-A", account: "bob", contentAccess: "policy-1"),
            ScopedContentCache.Scope(server: "server-B", account: "alice", contentAccess: "policy-1"),
        ]
        for scope in scopes {
            let permit = await cache.activate(scope: scope, validUntilContinuousUS: 200)
            try await cache.write(Data(scope.account.utf8), name: "resume", permit: permit)
        }
        func stored(_ scope: ScopedContentCache.Scope) async throws -> Data? {
            let permit = await cache.activate(scope: scope, validUntilContinuousUS: 200)
            return try await cache.read("resume", permit: permit)
        }

        try await cache.purge(server: "server-A", account: "alice")
        let purgedAccount = try await stored(scopes[0])
        let otherAccount = try await stored(scopes[1])
        let otherServer = try await stored(scopes[2])
        XCTAssertNil(purgedAccount)
        XCTAssertEqual(otherAccount, Data("bob".utf8))
        XCTAssertEqual(otherServer, Data("alice".utf8))

        try await cache.purge(server: "server-A")
        let purgedServer = try await stored(scopes[1])
        let untouched = try await stored(scopes[2])
        XCTAssertNil(purgedServer)
        XCTAssertEqual(untouched, Data("alice".utf8))
        try await cache.purge(server: "never-stored") // a missing partition is not an error
    }
}
#endif
