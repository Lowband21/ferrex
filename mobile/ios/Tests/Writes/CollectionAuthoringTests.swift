#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

/// Shared data validates the protocol. These fixtures supply the results of
/// that validation and exercise iOS admission, ordering and recovery only.
@MainActor
final class CollectionAuthoringTests: XCTestCase {
    nonisolated private static let collection = "bbbbbbbb-0000-4000-8000-000000000021"
    nonisolated private static let accepted = NativeCollectionWriteStatus.committed(
        collectionID: collection, revision: 14, available: false)
    private let family = CollectionAuthoring(request: { command, _, route in
        switch route {
        case .submit: return NativeRequest(.post, path: "api/v1/submit", body: .json(command.body))
        case .receipt: return NativeRequest(.get, path: "api/v1/receipt")
        case .outcome: return NativeRequest(.get, path: "api/v1/outcome")
        case .resolve: return NativeRequest(.post, path: "api/v1/resolve", body: .json(command.body))
        }
    }, decode: { _, _, _, response in
        guard response.isSuccess else { throw NativeRequestError.undecodable }
        switch String(decoding: response.body, as: UTF8.self) {
        case "verified receipt": return CollectionAuthoringTests.accepted
        case "verified rejection": return .conflict
        case "unresolved": return .unresolved
        default: throw NativeRequestError.undecodable
        }
    })

    private func edit(_ id: UUID = UUID(), value: String = "original") -> CollectionIntent {
        CollectionIntent(kind: "save_edits", operation: id.journalID, collection: Self.collection,
                         body: Data("{\n  \"title\" : \"\(value)\"  \n}".utf8))
    }

    private func capabilities(_ supported: Bool) throws -> NativeResponse {
        try WatchFixture.json(["status": "success", "data": [
            "schema_version": 1, "terminal_operation_resolution_v1": supported
        ]])
    }

    private func answer(_ body: String) -> NativeResponse {
        NativeResponse(status: 200, body: Data(body.utf8))
    }

    func testLostBuilderReceiptOnlyReadsUntilAnExplicitSameBodyRetry() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let original = CollectionIntent(kind: "create_from_proposal", operation: UUID().journalID,
                                        collection: nil, body: Data("{}".utf8))
        let operation = try family.operation(original, in: scope)
        try store.enqueue(operation, in: scope)
        let replay = JournalReplay(store: store, families: [family])
        let first = try await WatchFixture.dispatch(replay, scope)
        XCTAssertEqual(first.exchange.request.body, .json(original.body))
        let later = Date(timeIntervalSinceNow: -100)
        _ = try await replay.complete(first, response: nil, now: later)
        let reopened = JournalReplay(store: JournalStore(directory: store.directory), families: [family])
        let lookup = try await WatchFixture.dispatch(reopened, scope)
        XCTAssertEqual(lookup.exchange.request.method, .get)
        XCTAssertEqual(lookup.exchange.request.path, "api/v1/receipt")
        let unresolved = try await reopened.complete(lookup, response: nil, now: later)
        let retry = try family.retryBuilder(unresolved, in: scope)
        guard case .dispatch(let sent) = try await reopened.explicit(retry, in: scope) else { return XCTFail() }
        XCTAssertEqual(sent.exchange.request.body, .json(original.body))
        let confirmed = try await reopened.complete(sent, response: answer("verified receipt"), now: Date())
        XCTAssertEqual(try CollectionAuthoring.status(confirmed), Self.accepted)
        XCTAssertThrowsError(try family.retryBuilder(confirmed, in: scope))
    }

    func testOriginalBodyIsSubmittedOnceAndCompetingSaveCannotReplaceIt() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let original = edit()
        let operation = try family.operation(original, in: scope)
        let row = try store.enqueue(operation, in: scope, excludingPending: [family.name])
        XCTAssertEqual(try store.enqueue(operation, in: scope, excludingPending: [family.name]), row)
        XCTAssertThrowsError(try store.enqueue(family.operation(edit(operation.id, value: "changed"), in: scope),
                                                in: scope, excludingPending: [family.name])) {
            XCTAssertEqual($0 as? JournalError, .reusedID)
        }
        XCTAssertThrowsError(try store.enqueue(family.operation(edit(), in: scope), in: scope, excludingPending: [family.name])) {
            XCTAssertEqual($0 as? JournalError, .busy)
        }
        let replay = JournalReplay(store: store, families: [family])
        let first = try await WatchFixture.dispatch(replay, scope)
        XCTAssertEqual(first.exchange.request.body, .json(original.body))
        let result = try await replay.complete(first, response: answer("verified receipt"), now: Date())
        XCTAssertEqual(try CollectionAuthoring.status(result), Self.accepted)
        let reopened = JournalStore(directory: store.directory)
        XCTAssertEqual(try reopened.enqueue(operation, in: scope), result)
        XCTAssertNil(try reopened.head(in: scope, now: Date()))
        _ = try reopened.enqueue(family.operation(edit(), in: scope), in: scope, excludingPending: [family.name])
    }

    func testSameOperationIDInTwoAccountsCannotTransferResolutionOrAcknowledgeTheOtherEdit() async throws {
        let store = JournalFixture.store(self)
        let alice = try WriteScope(JournalFixture.identity())
        let bob = try WriteScope(JournalFixture.identity(account: JournalFixture.bob))
        let id = UUID()
        let one = edit(id, value: "Alice")
        let two = edit(id, value: "Bob")
        let replay = JournalReplay(store: store, families: [family])
        for (scope, command) in [(alice, one), (bob, two)] {
            let save = try family.operation(command, in: scope)
            try store.enqueue(save, in: scope, excludingPending: [family.name])
            let attempt = try await WatchFixture.dispatch(replay, scope)
            XCTAssertEqual(attempt.exchange.request.body, .json(command.body))
            // Only a negotiated outcome or resolver can supply a terminal
            // rejection. An ordinary submit failure stays uncertain.
            let row = try await replay.complete(attempt, response: answer("verified rejection"), now: Date())
            XCTAssertEqual(try CollectionAuthoring.status(row), .unresolved)
        }
        let pending = try XCTUnwrap(store.record(id, in: alice))
        let resolve = try family.resolution(pending, in: alice, capabilities: capabilities(true))
        do {
            _ = try await replay.explicit(resolve, in: bob)
            XCTFail("Resolution crossed accounts")
        } catch { XCTAssertEqual(error as? JournalError, .superseded) }
        guard case .dispatch(let sent) = try await replay.explicit(resolve, in: alice) else { return XCTFail() }
        XCTAssertEqual(sent.exchange.request.body, .json(one.body))
        _ = try await replay.complete(sent, response: answer("verified receipt"), now: Date())
        let disk = JournalStore(directory: store.directory)
        XCTAssertTrue(try disk.pending(family.name, in: alice).isEmpty)
        let retained = try XCTUnwrap(disk.record(id, in: bob))
        XCTAssertEqual(try CollectionAuthoring.intent(retained), two)
        XCTAssertEqual(try CollectionAuthoring.status(retained), .unresolved)
        XCTAssertThrowsError(try disk.enqueue(family.operation(edit(), in: bob), in: bob, excludingPending: [family.name])) {
            XCTAssertEqual($0 as? JournalError, .busy)
        }
    }

    func testRelaunchAfterPossibleDeliveryChecksCapabilitiesThenOnlyReadsReceiptsOrOutcomes() async throws {
        for supported in [false, true] {
            let store = JournalFixture.store(self)
            let scope = try WriteScope(JournalFixture.identity())
            let original = edit()
            let operation = try family.operation(original, in: scope)
            try store.enqueue(operation, in: scope)
            let first = JournalReplay(store: store, families: [family])
            let submit = try await WatchFixture.dispatch(first, scope)
            XCTAssertEqual(submit.exchange.request.method, .post)
            let restarted = JournalReplay(store: JournalStore(directory: store.directory), families: [family])
            var now = Date()
            for (index, reply) in [NativeResponse(status: 404), answer("unrelated receipt"),
                                   answer("unresolved"), answer("verified receipt")].enumerated() {
                let check = try await WatchFixture.dispatch(restarted, scope, now)
                XCTAssertEqual(check.exchange.request, CollectionAuthoring.capabilities)
                _ = try await restarted.complete(check, response: capabilities(supported), now: now)
                let read = try await WatchFixture.dispatch(restarted, scope, now)
                XCTAssertEqual(read.exchange.request.method, .get)
                XCTAssertEqual(read.exchange.request.path, supported ? "api/v1/outcome" : "api/v1/receipt")
                let row = try await restarted.complete(read, response: reply, now: now)
                XCTAssertEqual(try CollectionAuthoring.intent(row), original)
                if index < 3 {
                    XCTAssertEqual(try CollectionAuthoring.status(row), .unresolved)
                    XCTAssertEqual(row.failures, index + 1)
                    now = try XCTUnwrap(row.retryAt)
                } else {
                    XCTAssertEqual(try CollectionAuthoring.status(row), Self.accepted)
                }
            }
            XCTAssertNil(try store.head(in: scope, now: now))
        }
    }

    func testAmbiguousSubmitAndInterruptedExplicitResolutionNeverAuthorizeAnotherPOST() async throws {
        let store = JournalFixture.store(self)
        let identity = JournalFixture.identity()
        let scope = try WriteScope(identity)
        let binding = WriteBinding(scope: scope, generation: .init(operation: UUID(), server: identity.server,
                                                                   account: identity.account, epoch: 1))
        let original = edit()
        let operation = try family.operation(original, in: scope)
        try store.enqueue(operation, in: scope)
        let replay = JournalReplay(store: store, families: [family])
        let first = try await WatchFixture.dispatch(replay, scope)
        let unresolved = try await replay.complete(first, response: nil, now: Date())
        XCTAssertEqual(try CollectionAuthoring.status(unresolved), .unresolved)
        XCTAssertThrowsError(try family.resolution(unresolved, in: scope, capabilities: capabilities(false)))
        XCTAssertThrowsError(try family.resolution(unresolved, in: scope, capabilities: answer("malformed")))
        let explicit = try family.resolution(unresolved, in: scope, capabilities: capabilities(true))
        var sent = [NativeRequest]()
        let pump = JournalPump(replay: replay) { request, _ in
            sent.append(request)
            throw NativeRequestError.unreachable
        }
        defer { pump.bind(nil) }
        pump.bind(binding)
        try await pump.perform(explicit, for: binding)
        XCTAssertEqual(sent, [explicit.exchange.request])
        XCTAssertEqual(sent.first?.body, .json(original.body))
        let pending = try XCTUnwrap(store.record(operation.id, in: scope))
        XCTAssertEqual(try CollectionAuthoring.status(pending), .unresolved)
        try await pump.perform(explicit, for: binding)
        XCTAssertEqual(sent.count, 1, "a stale action was sent twice")
        pump.bind(nil)
        let restarted = JournalReplay(store: store, families: [family])
        let now = try XCTUnwrap(pending.retryAt)
        let check = try await WatchFixture.dispatch(restarted, scope, now)
        XCTAssertEqual(check.exchange.request, CollectionAuthoring.capabilities)
        _ = try await restarted.complete(check, response: capabilities(true), now: now)
        let read = try await WatchFixture.dispatch(restarted, scope, now)
        XCTAssertEqual(read.exchange.request.method, .get)
        let rejected = try await restarted.complete(read, response: answer("verified rejection"), now: now)
        XCTAssertEqual(try CollectionAuthoring.status(rejected), .conflict)
        XCTAssertNil(try store.head(in: scope, now: now))
    }
}
#endif
