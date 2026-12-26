#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class ViewingJournalTests: XCTestCase {
    func testChannelBeginStillNamesTheAdmittedPlayAfterRestart() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let occurrence = UUID()
        var event = WatchFixture.event()
        event.channelOccurrence = occurrence
        try store.enqueue(event.operation(id: UUID(), previous: nil), in: scope)
        for _ in 0..<2 {
            let replay = JournalReplay(store: JournalStore(directory: store.directory), families: [OrdinaryViewing()])
            let begin = try await WatchFixture.dispatch(replay, scope)
            XCTAssertEqual(begin.exchange.request.query, [.init("channel_occurrence", occurrence.uuidString.lowercased())])
        }
    }

    func testRestartAfterEveryDispatchPreservesBeginBindingSequenceAndTerminalIntent() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let run = UUID()
        let first = try WatchFixture.event(1, begin: run, media: WatchFixture.episode).operation(id: UUID(), previous: nil)
        let last = try WatchFixture.event(2, begin: run, media: WatchFixture.episode, terminal: .eof)
            .operation(id: UUID(), previous: first.id)
        try store.enqueue(first, in: scope)
        func reopen() -> JournalReplay {
            JournalReplay(store: JournalStore(directory: store.directory), families: [OrdinaryViewing()])
        }
        let begin = try await WatchFixture.dispatch(reopen(), scope)
        let request = begin.exchange.request
        XCTAssertEqual(request.method, .post)
        XCTAssertEqual(request.path, "api/v1/watch/viewings")
        let object = try WatchFixture.object(request)
        XCTAssertEqual(object["intent"] as? String, "replay_from_beginning")
        XCTAssertEqual(object["command_id"] as? String, run.journalID)
        XCTAssertEqual(object["media_id"] as? [String: String], ["Episode": WatchFixture.episode.logical.journalID])
        // EOF arrives while Begin is in flight and that reply is lost.
        try store.enqueue(last, in: scope)
        let second = reopen()
        let retried = try await WatchFixture.dispatch(second, scope)
        XCTAssertEqual(retried.exchange.request, request)
        let binding = WatchFixture.binding(WatchFixture.episode)
        _ = try await second.complete(retried, response: WatchFixture.success(binding), now: Date())

        let third = reopen()
        let heartbeat = try await WatchFixture.dispatch(third, scope)
        let path = "api/v1/watch/viewings/\(binding.viewing_id)/observations"
        XCTAssertEqual(heartbeat.exchange.request.path, path)
        let sent = try JSONDecoder().decode(ViewingObservation.self, from: WatchFixture.body(heartbeat.exchange.request))
        XCTAssertEqual(sent.binding, binding)
        XCTAssertEqual(sent.local_engine_generation, 42)
        XCTAssertEqual(sent.event_sequence, 1)
        XCTAssertEqual(sent.command_id, first.id.journalID)
        XCTAssertEqual(sent.expected_viewing_revision, 7)
        XCTAssertEqual(sent.position_ms, 11_000)
        XCTAssertEqual(sent.terminal, .heartbeat)
        let fourth = reopen()
        let again = try await WatchFixture.dispatch(fourth, scope)
        XCTAssertEqual(again.exchange.request, heartbeat.exchange.request)
        _ = try await fourth.complete(again, response: WatchFixture.success(WatchFixture.receipt(sent)), now: Date())
        let fifth = reopen()
        let eof = try await WatchFixture.dispatch(fifth, scope)
        let end = try JSONDecoder().decode(ViewingObservation.self, from: WatchFixture.body(eof.exchange.request))
        XCTAssertEqual(end.binding, binding, "The server's delivery revision never changes")
        XCTAssertEqual(end.event_sequence, 2)
        XCTAssertEqual(end.command_id, last.id.journalID)
        XCTAssertEqual(end.expected_viewing_revision, 8)
        XCTAssertEqual(end.terminal, .eof)
        let after = reopen()
        let repeated = try await WatchFixture.dispatch(after, scope)
        XCTAssertEqual(repeated.exchange.request, eof.exchange.request)
        _ = try await after.complete(repeated, response: WatchFixture.success(WatchFixture.receipt(end)), now: Date())
        try store.enqueue(last, in: scope)
        XCTAssertNil(try store.head(in: scope, now: Date()))
    }

    func testForeignBindingWrongReceiptAndOutOfDateServerCannotAdvanceHistory() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let event = WatchFixture.event(terminal: .stop)
        let command = try event.operation(id: UUID(), previous: nil)
        try store.enqueue(command, in: scope)
        let replay = JournalReplay(store: store, families: [OrdinaryViewing()])
        var now = Date()
        for invalid in [WatchFixture.binding(event.media, device: UUID()), WatchFixture.binding(WatchFixture.episode)] {
            let attempt = try await WatchFixture.dispatch(replay, scope, now)
            let result = try await replay.complete(attempt, response: WatchFixture.success(invalid), now: now)
            XCTAssertEqual(result.status, .pending)
            now = try XCTUnwrap(result.retryAt)
        }
        let begin = try await WatchFixture.dispatch(replay, scope, now)
        XCTAssertEqual(begin.exchange.request.path, "api/v1/watch/viewings")
        let issued = WatchFixture.binding(event.media)
        _ = try await replay.complete(begin, response: WatchFixture.success(issued), now: now)
        let attempt = try await WatchFixture.dispatch(replay, scope, now)
        let sent = try JSONDecoder().decode(ViewingObservation.self, from: WatchFixture.body(attempt.exchange.request))
        let wrong = WatchFixture.receipt(sent, id: UUID().journalID)
        let pending = try await replay.complete(attempt, response: WatchFixture.success(wrong), now: now)
        now = try XCTUnwrap(pending.retryAt)
        let retry = try await WatchFixture.dispatch(replay, scope, now)
        XCTAssertEqual(retry.exchange.request, attempt.exchange.request)
        let open = try WatchFixture.success(WatchFixture.receipt(sent, closed: false))
        let stillPending = try await replay.complete(retry, response: open, now: now)
        now = try XCTUnwrap(stillPending.retryAt)
        let stale = try await WatchFixture.dispatch(replay, scope, now)
        let refusal = try WatchFixture.json(["error": ["code": "watch_viewing_binding_changed",
                                                      "delivery": "rejected", "status": 409]], status: 409)
        let result = try await replay.complete(stale, response: refusal, now: now)
        XCTAssertEqual(result.status, .conflict)
        XCTAssertNil(try store.head(in: scope, now: now))
    }

    func testInvalidCountersAndPositionsNeverBecomeNetworkWork() {
        XCTAssertThrowsError(try WatchFixture.event(0).operation(id: UUID(), previous: nil))
        XCTAssertThrowsError(try WatchFixture.event(2).operation(id: UUID(), previous: nil))
        XCTAssertThrowsError(try WatchFixture.event(12).operation(id: UUID(), previous: UUID()))
        XCTAssertThrowsError(try WatchFixture.event().operation(id: UUID(), previous: UUID()))
    }
}
#endif
