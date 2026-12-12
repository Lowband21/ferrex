#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class WatchMutationTests: XCTestCase {
    let media = WatchFixture.movie

    private func item(_ watched: Bool, revision: Int64, count: Int64) -> GlobalWatchItem {
        GlobalWatchItem(media_id: media, canonical_media_key: WatchFixture.key(media), is_watched: watched,
                        completion_count: count, revision: revision, last_completed_at: nil)
    }

    private func response(for id: UUID, watched: Bool, delta: Int) throws -> NativeResponse {
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(item(watched, revision: 6, count: 2 + Int64(delta))))
        return try WatchFixture.json(["status": "success", "data": [
            "command_id": id.journalID, "action_id": UUID().journalID, "items": [json],
            "ordinary_watch_revision": 9, "count_delta": delta, "committed": true
        ]])
    }

    private func verifiedCommand(_ replay: JournalReplay, _ scope: WriteScope, _ now: Date,
                                 verifying item: GlobalWatchItem) async throws -> JournalAttempt {
        let check = try await WatchFixture.dispatch(replay, scope, now)
        XCTAssertEqual(check.exchange.request, try ManualWatch.query(item.media_id))
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(item))
        let answer = try WatchFixture.json(["status": "success", "data": [
            "version": 2, "items": [json], "watch_revision": 812
        ]])
        _ = try await replay.complete(check, response: answer, now: now)
        let attempt = try await WatchFixture.dispatch(replay, scope, now)
        XCTAssertEqual(attempt.exchange.request.path, "api/v1/watch/commands")
        return attempt
    }

    func testManualCommandsUseReviewedGlobalRevisionAndDemandMatchingReceiptAfterLoss() async throws {
        for watched in [true, false] {
            let scope = try WriteScope(JournalFixture.identity())
            let store = JournalFixture.store(self)
            let query = try ManualWatch.query(media)
            XCTAssertEqual(query.path, "api/v1/watch/global/query")
            let request = try WatchFixture.object(query)
            XCTAssertEqual(request["version"] as? Int, 2)
            XCTAssertEqual(request["media_ids"] as? [[String: String]], [["Movie": media.logical.journalID]])
            let target = item(!watched, revision: 5, count: 2)
            let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(target))
            let answer = try WatchFixture.json(["status": "success", "data": [
                "version": 2, "items": [json], "watch_revision": 812
            ]])
            XCTAssertEqual(try ManualWatch.item(media, from: answer), target)
            XCTAssertThrowsError(try ManualWatch.item(WatchFixture.episode, from: answer))
            let id = UUID()
            let operation = try ManualWatch.operation(id: id, target: target, watched: watched)
            try store.enqueue(operation, in: scope)
            let replay = JournalReplay(store: store, families: [ManualWatch()])
            let first = try await verifiedCommand(replay, scope, Date(), verifying: target)
            let command = try WatchFixture.object(first.exchange.request)
            XCTAssertEqual(first.exchange.request.path, "api/v1/watch/commands")
            XCTAssertEqual(command["version"] as? Int, 1)
            XCTAssertEqual(command["command_id"] as? String, id.journalID)
            let change = try XCTUnwrap(command["command"] as? [String: Any])
            XCTAssertEqual(change["kind"] as? String, watched ? "mark_watched" : "mark_unwatched")
            XCTAssertEqual(change["expected_revision"] as? Int, 5)
            XCTAssertEqual(change["media_id"] as? [String: String], ["Movie": media.logical.journalID])
            var now = Date()
            let reopened = JournalReplay(store: store, families: [ManualWatch()])
            let delta = watched ? 1 : 0
            for wrong in [try response(for: UUID(), watched: watched, delta: delta),
                          try response(for: id, watched: watched, delta: 1 - delta),
                          try response(for: id, watched: !watched, delta: delta)] {
                let retry = try await verifiedCommand(reopened, scope, now, verifying: target)
                XCTAssertEqual(retry.exchange.request, first.exchange.request)
                let record = try await reopened.complete(retry, response: wrong, now: now)
                XCTAssertEqual(record.status, .pending)
                now = try XCTUnwrap(record.retryAt)
            }
            let verified = try await verifiedCommand(reopened, scope, now, verifying: target)
            let receipt = try response(for: id, watched: watched, delta: delta)
            let result = try await reopened.complete(verified, response: receipt, now: now)
            guard case .committed = result.status else { return XCTFail() }
            XCTAssertEqual(try store.enqueue(operation, in: scope), result)
            XCTAssertNil(try store.head(in: scope, now: now))
        }
    }

    func testUnconfirmedRefusalAndRevisionConflictAreDifferent() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let target = item(false, revision: 8, count: 0)
        let operation = try ManualWatch.operation(id: UUID(), target: target, watched: true)
        try store.enqueue(operation, in: scope)
        let replay = JournalReplay(store: store, families: [ManualWatch()])
        var now = Date()
        for status in [401, 403, 409, 429, 502] {
            let attempt = try await verifiedCommand(replay, scope, now, verifying: target)
            let rejected = try await replay.complete(attempt, response: .init(status: status), now: now)
            XCTAssertEqual(rejected.status, .pending)
            now = try XCTUnwrap(rejected.retryAt)
        }
        let last = try await verifiedCommand(replay, scope, now, verifying: target)
        let refusal = try WatchFixture.json(["error": ["code": "watch_revision_changed", "delivery": "rejected",
                                                      "status": 409]], status: 409)
        let result = try await replay.complete(last, response: refusal, now: now)
        XCTAssertEqual(result.status, .conflict)
        XCTAssertNil(try store.head(in: scope, now: now))
    }

    func testSetupRefusalKeepsTheOriginalViewingAheadOfAReviewedMarkAcrossRestart() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let eof = try WatchFixture.event(terminal: .eof).operation(id: UUID(), previous: nil)
        let mark = try ManualWatch.operation(id: UUID(), target: item(false, revision: 5, count: 2), watched: true)
        let other = try ClearProgress.operation(id: UUID(), media: WatchFixture.episode,
            expected: NativeSavedProgress(position: 20, duration: 100, completed: false))
        for operation in [eof, mark, other] { try store.enqueue(operation, in: scope) }
        func reopen() -> JournalReplay {
            JournalReplay(store: JournalStore(directory: store.directory),
                          families: [ManualWatch(), ClearProgress(), OrdinaryViewing()])
        }
        let now = Date()
        let replay = reopen()
        let first = try await WatchFixture.dispatch(replay, scope, now)
        let setup = try WatchFixture.json(["error": ["code": "watch_state_initialization_required",
                                                     "delivery": "rejected", "status": 409]], status: 409)
        let pending = try await replay.complete(first, response: setup, now: now)
        let due = try XCTUnwrap(pending.retryAt)
        XCTAssertEqual(pending.status, .pending)

        let restarted = reopen()
        let independent = try await WatchFixture.dispatch(restarted, scope, now)
        XCTAssertEqual(independent.record.operation, other)
        let absent = try WatchFixture.json(["status": "success", "data": NSNull()])
        _ = try await restarted.complete(independent, response: absent, now: now)
        guard case .idle(let next) = try await restarted.next(in: scope, now: now) else { return XCTFail() }
        XCTAssertEqual(next, due)

        let begin = try await WatchFixture.dispatch(restarted, scope, due)
        XCTAssertEqual(begin.exchange.request, first.exchange.request)
        let binding = try WatchFixture.success(WatchFixture.binding(media))
        _ = try await restarted.complete(begin, response: binding, now: due)
        let observation = try await WatchFixture.dispatch(restarted, scope, due)
        let sent = try JSONDecoder().decode(ViewingObservation.self, from: WatchFixture.body(observation.exchange.request))
        XCTAssertEqual(sent.command_id, eof.id.journalID)
        let receipt = try WatchFixture.success(WatchFixture.receipt(sent))
        _ = try await restarted.complete(observation, response: receipt, now: due)

        // Completion can have advanced the global revision since the user
        // reviewed the mark. Do not silently count another completion.
        let delayed = try await verifiedCommand(restarted, scope, due, verifying: item(true, revision: 6, count: 3))
        XCTAssertEqual(delayed.record.operation, mark)
        let change = try XCTUnwrap(WatchFixture.object(delayed.exchange.request)["command"] as? [String: Any])
        XCTAssertEqual(change["expected_revision"] as? Int, 5)
        let changed = try WatchFixture.json(["error": ["code": "watch_revision_changed",
                                                       "delivery": "rejected", "status": 409]], status: 409)
        let outcome = try await restarted.complete(delayed, response: changed, now: due)
        XCTAssertEqual(outcome.status, .conflict)
        XCTAssertNil(try store.head(in: scope, now: due))
    }

    private func progress(_ position: Double) throws -> NativeResponse {
        try WatchFixture.json(["status": "success", "data": ["media_id": media.logical.journalID,
            "position": position, "duration": 100, "percentage": position, "is_completed": false]])
    }

    func testClearRechecksBeforeDeleteAndNeverDeletesAgainAfterPossibleDelivery() async throws {
        for unchanged in [false, true] {
            let scope = try WriteScope(JournalFixture.identity())
            let store = JournalFixture.store(self)
            let operation = try ClearProgress.operation(id: UUID(), media: media,
                expected: NativeSavedProgress(position: 34, duration: 100, completed: false))
            try store.enqueue(operation, in: scope)
            let first = JournalReplay(store: store, families: [ClearProgress()])
            var now = Date()
            let preflight = try await WatchFixture.dispatch(first, scope, now)
            XCTAssertEqual(preflight.exchange.request.method, .get)
            XCTAssertEqual(preflight.exchange.request.path, "api/v1/media/\(media.logical.journalID)/progress")
            let lost = try await first.complete(preflight, response: nil, now: now)
            now = try XCTUnwrap(lost.retryAt)
            let repeatRead = try await WatchFixture.dispatch(first, scope, now)
            XCTAssertEqual(preflight.exchange.request, repeatRead.exchange.request)
            _ = try await first.complete(repeatRead, response: progress(34), now: now)
            let delete = try await WatchFixture.dispatch(first, scope, now)
            XCTAssertEqual(delete.exchange.request.method, .delete)
            XCTAssertEqual(delete.exchange.request.path, "api/v1/watch/progress/\(media.logical.journalID)")
            // Interrupted after the DELETE might have reached the server.
            let reopened = JournalReplay(store: store, families: [ClearProgress()])
            let verify = try await WatchFixture.dispatch(reopened, scope, now)
            XCTAssertEqual(verify.exchange.request, preflight.exchange.request)
            let missing = try WatchFixture.json(["status": "success"])
            let unproven = try await reopened.complete(verify, response: missing, now: now)
            now = try XCTUnwrap(unproven.retryAt)
            let check = try await WatchFixture.dispatch(reopened, scope, now)
            XCTAssertEqual(check.exchange.request, preflight.exchange.request)
            let after = try unchanged ? progress(34) : WatchFixture.json(["status": "success", "data": NSNull()])
            let result = try await reopened.complete(check, response: after, now: now)
            XCTAssertEqual(result.status, unchanged ? .conflict : .committed(Data()))
            XCTAssertNil(try store.head(in: scope, now: now))
        }
    }

    func testRestartAfterPreflightRechecksBeforeDeletingNewProgress() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        try store.enqueue(ClearProgress.operation(id: UUID(), media: media,
            expected: NativeSavedProgress(position: 34, duration: 100, completed: false)), in: scope)
        let first = JournalReplay(store: store, families: [ClearProgress()])
        let preflight = try await WatchFixture.dispatch(first, scope)
        _ = try await first.complete(preflight, response: progress(34), now: Date())
        let restarted = JournalReplay(store: store, families: [ClearProgress()])
        let recheck = try await WatchFixture.dispatch(restarted, scope)
        XCTAssertEqual(recheck.exchange.request, preflight.exchange.request)
        let answer = try await restarted.complete(recheck, response: progress(57), now: Date())
        XCTAssertEqual(answer.status, .conflict)
        XCTAssertNil(try store.head(in: scope, now: Date()))
    }

    func testClearDetectsNewProgressWithoutSendingDeleteAndCommitsOnlyOnNoContent() async throws {
        for position in [33.0, 42.0] {
            let scope = try WriteScope(JournalFixture.identity())
            let store = JournalFixture.store(self)
            try store.enqueue(ClearProgress.operation(id: UUID(), media: media,
                expected: NativeSavedProgress(position: 33, duration: 100, completed: false)), in: scope)
            let replay = JournalReplay(store: store, families: [ClearProgress()])
            let read = try await WatchFixture.dispatch(replay, scope)
            let checked = try await replay.complete(read, response: progress(position), now: Date())
            if position == 33 {
                let delete = try await WatchFixture.dispatch(replay, scope)
                let done = try await replay.complete(delete, response: .init(status: 204), now: Date())
                XCTAssertEqual(done.status, .committed(Data()))
            } else {
                XCTAssertEqual(checked.status, .conflict)
            }
            XCTAssertNil(try store.head(in: scope, now: Date()))
        }
    }
}
#endif
