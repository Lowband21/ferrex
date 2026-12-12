#if os(iOS)
import Foundation
import FerrexPresentationCore
import SQLite3
import XCTest
@testable import FerrexFoundation

enum JournalFixture {
    static let alice = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
    static let bob = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
    static let server = "cccccccc-cccc-4ccc-8ccc-cccccccccccc"
    static let device = UUID(uuidString: "11111111-1111-4111-8111-111111111111")!
    static let session = UUID(uuidString: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee")!

    static func identity(account: String = alice, origin: String = "https://one.example",
                         serverID: String = server, policy: Int64 = 1, corpus: Int64 = 1,
                         epoch: UInt64 = 1, libraries: [String] = ["one", "two"],
                         deviceID: UUID = device, grantAccount: String? = nil) -> NativeSessionIdentity {
        NativeSessionIdentity(
            authority: Authority(account: account, server: origin, epoch: epoch, corpusRevision: UInt64(corpus)),
            access: AccessSnapshot(accountId: grantAccount ?? account, serverId: serverID, policyRevision: policy,
                                   corpusRevision: corpus, permittedLibraryIds: libraries,
                                   verifiedAt: "2026-12-01T00:00:00Z", expiresAt: "2026-12-01T01:00:00Z"),
            deviceID: deviceID, deviceSessionID: session)
    }

    static func operation(_ stream: String = "watch", id: UUID = UUID(), previous: UUID? = nil,
                          payload: String = "intent") -> JournalOperation {
        JournalOperation(id: id, family: "test", stream: stream, previous: previous, payload: Data(payload.utf8))
    }

    static func store(_ test: XCTestCase) -> JournalStore {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        test.addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        return JournalStore(directory: root)
    }
}

final class JournalStoreTests: XCTestCase {
    func testRelaunchRetainsIntentDispatchCheckpointAndReceiptAcrossDuplicateEnqueue() throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let operation = JournalFixture.operation()
        let pending = try store.enqueue(operation, in: scope)
        let dispatched = try store.replace(pending, in: scope) { $0.checkpoint = Data("exact bytes".utf8) }
        let reopened = JournalStore(directory: store.directory)
        XCTAssertEqual(try reopened.enqueue(operation, in: scope), dispatched)
        XCTAssertThrowsError(try reopened.enqueue(JournalFixture.operation(id: operation.id, payload: "collision"),
                                                  in: scope)) { XCTAssertEqual($0 as? JournalError, .reusedID) }
        XCTAssertThrowsError(try store.replace(pending, in: scope) { $0.status = .conflict })
        let receipt = Data("receipt".utf8)
        let settled = try reopened.replace(dispatched, in: scope) { $0.status = .committed(receipt) }
        XCTAssertEqual(try store.enqueue(operation, in: scope), settled)
        XCTAssertEqual(try store.record(operation.id, in: scope)?.status, .committed(receipt))
        XCTAssertThrowsError(try store.replace(settled, in: scope) { $0.status = .pending })
        XCTAssertNil(try store.head(in: scope, now: Date()))
    }

    func testDeferredHeadFencesItsSuccessorWithoutBlockingAnotherStream() throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let first = try store.enqueue(JournalFixture.operation(), in: scope)
        let next = try store.enqueue(JournalFixture.operation(previous: first.operation.id), in: scope)
        let other = try store.enqueue(JournalFixture.operation("collection"), in: scope)
        let now = Date()
        let deferred = try store.replace(first, in: scope) {
            $0.failures = 1
            $0.retryAt = now.addingTimeInterval(45)
        }
        XCTAssertEqual(try store.head(in: scope, now: now), other)
        try store.replace(other, in: scope) { $0.status = .conflict }
        XCTAssertEqual(try store.head(in: scope, now: now), deferred)
        try store.replace(deferred, in: scope) { $0.status = .committed(Data()) }
        XCTAssertEqual(try store.head(in: scope, now: now), next)
        XCTAssertThrowsError(try store.enqueue(JournalFixture.operation("other", previous: first.operation.id), in: scope))
    }

    func testPendingRecordsAreInvisibleToOtherAuthorityEvenAtTheSameAddress() throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let operation = JournalFixture.operation()
        try store.enqueue(operation, in: scope)
        for other in [
            JournalFixture.identity(account: JournalFixture.bob),
            JournalFixture.identity(origin: "https://two.example"),
            JournalFixture.identity(serverID: UUID().uuidString),
            JournalFixture.identity(policy: 2),
            JournalFixture.identity(libraries: ["one"]),
            JournalFixture.identity(deviceID: UUID())
        ] {
            let partition = try WriteScope(other)
            XCTAssertNil(try store.record(operation.id, in: partition))
            XCTAssertNil(try store.head(in: partition, now: Date()))
            XCTAssertThrowsError(try store.enqueue(JournalFixture.operation(previous: operation.id), in: partition))
        }
        XCTAssertThrowsError(try WriteScope(JournalFixture.identity(grantAccount: JournalFixture.bob)))
        let renewed = try WriteScope(JournalFixture.identity(corpus: 2, epoch: 99, libraries: ["two", "one"]))
        XCTAssertEqual(try store.pending("test", in: renewed).map(\.operation), [operation])
        let bytes = try Data(contentsOf: store.directory.appendingPathComponent("operations.sqlite"))
        XCTAssertNil(bytes.range(of: Data("https://one.example".utf8)))
        XCTAssertNil(bytes.range(of: Data(JournalFixture.alice.utf8)))
    }

    func testConcurrentWritersAgreeOnOneOriginalAndNeverLoseIndependentIntents() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let shared = JournalFixture.operation()
        try await withThrowingTaskGroup(of: Void.self) { group in
            for index in 0..<12 {
                group.addTask {
                    let reopened = JournalStore(directory: store.directory)
                    try reopened.enqueue(shared, in: scope)
                    try reopened.enqueue(JournalFixture.operation(payload: "command \(index)"), in: scope)
                }
            }
            try await group.waitForAll()
        }
        let operations = try store.pending("test", in: scope).map(\.operation)
        XCTAssertEqual(operations.first, shared)
        XCTAssertEqual(Set(operations.map(\.id)).count, 13)
        XCTAssertEqual(operations.count, 13)
    }

    func testSimultaneousExclusiveActionsAdmitExactlyOneUntilItSettles() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let accepted = try await withThrowingTaskGroup(of: JournalRecord?.self) { group in
            for _ in 0..<12 {
                group.addTask {
                    do {
                        return try store.enqueue(JournalFixture.operation(), in: scope, excludingPending: ["test"])
                    } catch JournalError.busy { return nil }
                }
            }
            var winners = [JournalRecord]()
            for try await result in group { if let result { winners.append(result) } }
            return winners
        }
        XCTAssertEqual(accepted.count, 1)
        let first = try XCTUnwrap(accepted.first)
        XCTAssertEqual(try store.enqueue(first.operation, in: scope, excludingPending: ["test"]), first)
        try store.replace(first, in: scope) { $0.status = .conflict }
        let next = try store.enqueue(JournalFixture.operation(), in: scope, excludingPending: ["test"])
        XCTAssertEqual(try store.head(in: scope, now: Date()), next)
    }

    func testHistoryLimitKeepsPendingParentAndOtherScopesUntilTheChildSettles() throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let other = try WriteScope(JournalFixture.identity(account: JournalFixture.bob))
        let original = JournalFixture.operation()
        let saved = try store.enqueue(original, in: scope)
        let parent = try store.replace(saved, in: scope) { $0.status = .committed(Data("parent".utf8)) }
        let child = try store.enqueue(JournalFixture.operation(previous: original.id), in: scope)
        let independent = try store.enqueue(original, in: other)
        try store.replace(independent, in: other) { $0.status = .conflict }
        var oldest: UUID?
        for _ in 0..<130 {
            let item = try store.enqueue(JournalFixture.operation("another"), in: scope)
            oldest = oldest ?? item.operation.id
            try store.replace(item, in: scope) { $0.status = .committed(Data()) }
        }
        let reopened = JournalStore(directory: store.directory)
        XCTAssertNil(try reopened.record(XCTUnwrap(oldest), in: scope))
        XCTAssertEqual(try reopened.head(in: scope, now: Date()), child)
        XCTAssertEqual(try reopened.record(original.id, in: scope), parent)
        let result = try reopened.replace(child, in: scope) { $0.status = .committed(Data()) }
        // This child was enqueued before the other 130 commands. Its
        // brand-new acknowledgement still has to protect a duplicate.
        XCTAssertEqual(try reopened.record(child.operation.id, in: scope), result)
        XCTAssertEqual(try reopened.enqueue(child.operation, in: scope), result)
        XCTAssertNil(try reopened.record(original.id, in: scope))
        XCTAssertEqual(try reopened.record(original.id, in: other)?.status, .conflict)
    }

    func testRecentAdmissionStaysAvailableWhileOlderDeferredStreamsSettle() throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        // An active player's next event needs the preceding receipt, even
        // if a large offline backlog from other titles drains in between.
        let backlog = try (0..<130).map { try store.enqueue(JournalFixture.operation("old/\($0)"), in: scope) }
        let active = try store.enqueue(JournalFixture.operation("current"), in: scope)
        let receipt = try store.replace(active, in: scope) { $0.status = .committed(Data()) }
        for earlier in backlog {
            try store.replace(earlier, in: scope) { $0.status = .committed(Data()) }
        }
        let reopened = JournalStore(directory: store.directory)
        XCTAssertEqual(try reopened.record(active.operation.id, in: scope), receipt)
        let follow = JournalFixture.operation("current", previous: active.operation.id)
        try reopened.enqueue(follow, in: scope)
        XCTAssertEqual(try reopened.head(in: scope, now: Date())?.operation, follow)
        XCTAssertNil(try reopened.record(backlog[0].operation.id, in: scope))
    }

    func testMissingAuthorityAndInvalidOperationIDsAreRefusedBeforePersistence() throws {
        let zero = try XCTUnwrap(UUID(uuidString: "00000000-0000-0000-0000-000000000000"))
        for identity in [JournalFixture.identity(deviceID: zero), JournalFixture.identity(serverID: zero.uuidString),
                         JournalFixture.identity(account: zero.uuidString), JournalFixture.identity(policy: 0)] {
            XCTAssertThrowsError(try WriteScope(identity)) { XCTAssertEqual($0 as? JournalError, .invalidScope) }
        }
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        for operation in [JournalFixture.operation(id: zero), JournalFixture.operation("media\u{0}other"),
                          JournalFixture.operation(payload: ""),
                          JournalFixture.operation(payload: String(repeating: "a", count: JournalStore.maxPayloadBytes + 1))] {
            XCTAssertThrowsError(try store.enqueue(operation, in: scope)) {
                XCTAssertEqual($0 as? JournalError, .invalidOperation)
            }
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.directory.path))
    }

    func testContainerAliasReopensTheSameQueueButDatabaseLinksAreRefused() throws {
        let manager = FileManager.default
        let root = JournalFixture.store(self).directory
        let container = root.appendingPathComponent("Container", isDirectory: true)
        let alias = root.appendingPathComponent("ContainerAlias", isDirectory: true)
        try manager.createDirectory(at: container, withIntermediateDirectories: true)
        try manager.createSymbolicLink(at: alias, withDestinationURL: container)
        let relative = "Library/Application Support/FerrexWrites"
        let fromAlias = JournalStore(directory: alias.appendingPathComponent(relative, isDirectory: true))
        let direct = JournalStore(directory: container.appendingPathComponent(relative, isDirectory: true))
        let scope = try WriteScope(JournalFixture.identity())
        let original = try fromAlias.enqueue(JournalFixture.operation(), in: scope)
        XCTAssertEqual(try direct.record(original.operation.id, in: scope), original)
        let next = try direct.enqueue(JournalFixture.operation(), in: scope)
        XCTAssertEqual(try fromAlias.pending("test", in: scope), [original, next])

        let unrelated = root.appendingPathComponent("Other", isDirectory: true)
        try manager.createDirectory(at: unrelated, withIntermediateDirectories: true)
        let file = direct.directory.appendingPathComponent("operations.sqlite")
        try manager.createSymbolicLink(at: unrelated.appendingPathComponent("operations.sqlite"), withDestinationURL: file)
        let redirected = JournalStore(directory: unrelated)
        XCTAssertThrowsError(try redirected.enqueue(JournalFixture.operation(), in: scope))
        XCTAssertEqual(try direct.pending("test", in: scope), [original, next])
    }

    func testNewerSchemaAndDamagedIntentCannotBeReplacedOrSentOnRestart() throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let first = try store.enqueue(JournalFixture.operation(), in: scope)
        let next = try store.enqueue(JournalFixture.operation(), in: scope)
        let path = store.directory.appendingPathComponent("operations.sqlite").path
        func changeFile(_ statement: String) throws {
            var file: OpaquePointer?
            defer { sqlite3_close(file) }
            guard sqlite3_open_v2(path, &file, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK,
                  sqlite3_exec(file, statement, nil, nil, nil) == SQLITE_OK else { throw JournalError.unavailable }
        }
        let reopened = JournalStore(directory: store.directory)
        try changeFile("PRAGMA user_version = 999")
        XCTAssertThrowsError(try reopened.enqueue(JournalFixture.operation(), in: scope)) {
            XCTAssertEqual($0 as? JournalError, .corrupt)
        }
        try changeFile("PRAGMA user_version = 1")
        XCTAssertEqual(try reopened.pending("test", in: scope), [first, next])

        // Keep SQLite intact and damage just the oldest intent's integrity check.
        try changeFile("UPDATE writes SET digest = zeroblob(32) WHERE seq = (SELECT min(seq) FROM writes)")
        XCTAssertThrowsError(try reopened.head(in: scope, now: Date())) {
            XCTAssertEqual($0 as? JournalError, .corrupt)
        }
        XCTAssertThrowsError(try reopened.enqueue(first.operation, in: scope)) {
            XCTAssertEqual($0 as? JournalError, .corrupt)
        }
        XCTAssertEqual(try reopened.record(next.operation.id, in: scope), next)
    }

    func testFailedTransactionAndCorruptFileCannotBeMistakenForAnEmptyJournal() throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let original = try store.enqueue(JournalFixture.operation(), in: scope)
        XCTAssertThrowsError(try store.replace(original, in: scope) {
            $0.status = .committed(Data())
            throw JournalError.unavailable
        })
        XCTAssertEqual(try store.head(in: scope, now: Date()), original)
        let file = store.directory.appendingPathComponent("operations.sqlite")
        let junk = Data(repeating: 65, count: 1024)
        try junk.write(to: file)
        XCTAssertThrowsError(try store.head(in: scope, now: Date()))
        XCTAssertThrowsError(try store.enqueue(JournalFixture.operation(), in: scope))
        XCTAssertEqual(try Data(contentsOf: file), junk)
    }
}
#endif
