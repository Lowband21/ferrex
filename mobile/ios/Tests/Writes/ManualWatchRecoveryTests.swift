#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class ManualWatchRecoveryTests: XCTestCase {
    private let media = WatchFixture.movie

    private func row(movie: Int64 = 501, watched: Bool = false) -> GlobalWatchItem {
        let key = WatchKey(kind: "movie", provider: "tmdb", movie_id: movie, series_id: nil,
                           season_number: nil, episode_number: nil)
        return GlobalWatchItem(media_id: media, canonical_media_key: key, is_watched: watched,
                               completion_count: watched ? 3 : 2, revision: watched ? 6 : 5, last_completed_at: nil)
    }

    private func queryResult(_ item: GlobalWatchItem) throws -> NativeResponse {
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(item))
        return try WatchFixture.json(["status": "success", "data": [
            "version": 2, "items": [json], "watch_revision": 12
        ]])
    }

    func testRetargetedMediaWithTheSameRevisionCannotReceiveAQueuedMark() async throws {
        for restartAfterCheck in [false, true] {
            let store = JournalFixture.store(self)
            let scope = try WriteScope(JournalFixture.identity())
            let operation = try ManualWatch.operation(id: UUID(), target: row(), watched: true)
            try store.enqueue(operation, in: scope)
            if restartAfterCheck {
                let first = JournalReplay(store: store, families: [ManualWatch()])
                let read = try await WatchFixture.dispatch(first, scope)
                XCTAssertEqual(read.exchange.request, try ManualWatch.query(media))
                _ = try await first.complete(read, response: queryResult(row()), now: Date())
            }
            // Rescanning leaves the login grant and the logical UUID intact.
            // Both titles happen to have the same global watch revision.
            let restored = try WriteScope(JournalFixture.identity(corpus: 20))
            let replay = JournalReplay(store: JournalStore(directory: store.directory), families: [ManualWatch()])
            let read = try await WatchFixture.dispatch(replay, restored)
            XCTAssertEqual(read.exchange.request, try ManualWatch.query(media))
            let result = try await replay.complete(read, response: queryResult(row(movie: 502)), now: Date())
            XCTAssertEqual(result.status, .conflict)
            XCTAssertNil(try store.head(in: scope, now: Date()))
        }
    }

    func testUncertainDeliveryWaitsForTheOriginalKeyAndNeverRebasesTheBody() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let operation = try ManualWatch.operation(id: UUID(), target: row(), watched: true)
        try store.enqueue(operation, in: scope)
        let first = JournalReplay(store: store, families: [ManualWatch()])
        let identity = try await WatchFixture.dispatch(first, scope)
        XCTAssertEqual(identity.exchange.request, try ManualWatch.query(media))
        _ = try await first.complete(identity, response: queryResult(row()), now: Date())
        let sent = try await WatchFixture.dispatch(first, scope)
        XCTAssertEqual(sent.exchange.request.path, "api/v1/watch/commands")
        // Stop after dispatch. A changed title cannot confirm or repeat it.
        let replay = JournalReplay(store: JournalStore(directory: store.directory), families: [ManualWatch()])
        var now = Date()
        for reply in [try queryResult(row(movie: 502)), NativeResponse(status: 404)] {
            let check = try await WatchFixture.dispatch(replay, scope, now)
            XCTAssertEqual(check.exchange.request, identity.exchange.request)
            let result = try await replay.complete(check, response: reply, now: now)
            XCTAssertEqual(result.status, .unresolved)
            XCTAssertEqual(result.operation, operation)
            now = try XCTUnwrap(result.retryAt)
        }
        // A newer revision on the original key might reflect our own
        // change. The server checks its saved receipt before the revision.
        let check = try await WatchFixture.dispatch(replay, scope, now)
        XCTAssertEqual(check.exchange.request, identity.exchange.request)
        let current = row(watched: true)
        _ = try await replay.complete(check, response: queryResult(current), now: now)
        let retry = try await WatchFixture.dispatch(replay, scope, now)
        XCTAssertEqual(retry.exchange.request, sent.exchange.request)
        let item = try JSONSerialization.jsonObject(with: JSONEncoder().encode(current))
        let receipt = try WatchFixture.json(["status": "success", "data": [
            "command_id": operation.id.journalID, "action_id": UUID().journalID, "items": [item],
            "ordinary_watch_revision": 9, "count_delta": 1, "committed": true
        ]])
        let committed = try await replay.complete(retry, response: receipt, now: now)
        guard case .committed = committed.status else { return XCTFail() }
        XCTAssertTrue(try store.pending(ManualWatch.name, in: scope).isEmpty)
    }
}
#endif
