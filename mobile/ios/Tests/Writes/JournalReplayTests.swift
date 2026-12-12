#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

private struct FixtureFamily: JournalFamily {
    let name = "test"
    var beforePreparation: (@Sendable () throws -> Void)?

    func prepare(_ record: JournalRecord, previous: JournalStatus?, scope: WriteScope) throws -> JournalAction {
        try beforePreparation?()
        if record.operation.previous != nil {
            guard case .committed = previous else { return .conflict }
        }
        let bytes = record.operation.payload
        let request = NativeRequest(.post, path: "api/v1/fixture", body: .json(bytes))
        return .send(JournalExchange(request: request, checkpoint: bytes) { response in
            if response.status == 409 { return .conflict }
            guard response.status == 200, response.body == bytes else { return .retry }
            return .committed(response.body)
        })
    }
}

@MainActor
final class JournalReplayTests: XCTestCase {
    func testPlaybackOnlyLoginRecoversJustItsOwnClearAndCannotAuthorizeOtherWrites() async throws {
        let journal = JournalFixture.store(self)
        let account = JournalFixture.identity()
        func login(_ type: NativeSessionScope) -> NativeSessionIdentity {
            NativeSessionIdentity(authority: account.authority, access: account.access,
                                  deviceID: account.deviceID, deviceSessionID: account.deviceSessionID,
                                  loginGeneration: UUID(), scope: type)
        }
        let first = login(.full)
        let second = login(.full)
        let full = try WriteScope(first)
        let limited = try WriteScope(login(.playback))
        XCTAssertNotEqual(first.loginGeneration, second.loginGeneration)
        XCTAssertEqual(try WriteScope(second), full)
        XCTAssertNotEqual(limited, full)
        let original = try WatchFixture.event().operation(id: UUID(), previous: nil)
        try journal.enqueue(original, in: full)
        let clear = try ClearProgress.operation(id: UUID(), media: WatchFixture.movie,
                                                expected: .init(position: 15, duration: 120, completed: false))
        try journal.enqueue(clear, in: limited)

        // A future or downgraded client may leave work this login cannot
        // send, even within the same partition. Refuse dispatch and explicit
        // resolution. Do not skip a denied head to reach its successor.
        let other = try journal.enqueue(JournalFixture.operation(WatchFixture.episode.stream), in: limited)
        let unresolved = try journal.replace(other, in: limited) { $0.status = .unresolved }
        let blocked = try ClearProgress.operation(id: UUID(), media: WatchFixture.episode,
                                                  expected: .init(position: 32, duration: 90, completed: false))
        try journal.enqueue(blocked, in: limited)
        let exchange = JournalExchange(request: NativeRequest(.post, path: "api/v1/fixture"),
                                       checkpoint: nil) { _ in .conflict }
        let action = JournalAttempt(scope: limited, record: unresolved, exchange: exchange)
        let replay = JournalReplay(store: journal, families: [FixtureFamily(), OrdinaryViewing(),
                                                              ManualWatch(), ClearProgress(), CollectionAuthoring.shared])
        for name in [OrdinaryViewing.name, ManualWatch.name, CollectionAuthoring.name, "test"] {
            XCTAssertTrue(replay.supports(name, in: full))
            XCTAssertFalse(replay.supports(name, in: limited))
        }
        do {
            _ = try await replay.explicit(action, in: limited)
            XCTFail("A playback-only login authorized a full-login operation")
        } catch { XCTAssertEqual(error as? JournalError, .superseded) }
        let firstRead = try await WatchFixture.dispatch(replay, limited)
        XCTAssertEqual(firstRead.record.operation, clear)
        let missing = try WatchFixture.json(["status": "success", "data": NSNull()])
        let settled = try await replay.complete(firstRead, response: missing, now: Date())
        XCTAssertEqual(settled.status, .committed(Data()))
        guard case .idle(nil) = try await replay.next(in: limited, now: Date()) else { return XCTFail() }
        XCTAssertEqual(try journal.record(other.operation.id, in: limited), unresolved)
        XCTAssertEqual(try journal.pending(ClearProgress.name, in: limited).map(\.operation), [blocked])
        let restored = try await WatchFixture.dispatch(replay, WriteScope(second))
        XCTAssertEqual(restored.record.operation, original)
    }

    func testKillBeforeSendAndLostAcknowledgementUseOriginalBytesAndDurableBackoff() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let original = JournalFixture.operation()
        try store.enqueue(original, in: scope)
        let now = Date()
        let one = JournalReplay(store: store, families: [FixtureFamily()])
        guard case .dispatch(let first) = try await one.next(in: scope, now: now) else { return XCTFail() }
        XCTAssertEqual(try store.record(original.id, in: scope)?.checkpoint, original.payload)
        // A crash on either side of a send leaves exactly the same facts.
        let two = JournalReplay(store: JournalStore(directory: store.directory), families: [FixtureFamily()])
        guard case .dispatch(let second) = try await two.next(in: scope, now: now) else { return XCTFail() }
        XCTAssertEqual(first.exchange.request, second.exchange.request)
        do {
            _ = try await one.complete(first, response: .init(status: 200, body: original.payload), now: now)
            XCTFail("A late reply settled a different attempt")
        } catch { XCTAssertEqual(error as? JournalError, .superseded) }
        let retry = try await two.complete(second, response: nil, now: now)
        XCTAssertEqual(retry.retryAt, now.addingTimeInterval(2))
        let three = JournalReplay(store: store, families: [FixtureFamily()])
        guard case .idle(let date) = try await three.next(in: scope, now: now) else { return XCTFail() }
        XCTAssertEqual(date, retry.retryAt)
        let after = try XCTUnwrap(date)
        guard case .dispatch(let attempt) = try await three.next(in: scope, now: after) else { return XCTFail() }
        let malformed = NativeResponse(status: 200, headers: ["Retry-After": "17"], body: Data("unrelated".utf8))
        let waiting = try await three.complete(attempt, response: malformed, now: after)
        XCTAssertEqual(waiting.status, .pending)
        XCTAssertEqual(waiting.retryAt, after.addingTimeInterval(17))
        let later = after.addingTimeInterval(18)
        guard case .dispatch(let last) = try await three.next(in: scope, now: later) else { return XCTFail() }
        XCTAssertEqual(last.exchange.request, first.exchange.request)
        let ack = try await three.complete(last, response: .init(status: 200, body: original.payload), now: later)
        XCTAssertEqual(ack.status, .committed(original.payload))
        XCTAssertNil(try store.head(in: scope, now: later))
    }

    func testRelaunchWakesAtSavedDeadlineAndRetiresTheOldLoginTimer() async throws {
        let store = JournalFixture.store(self)
        let first = try binding(JournalFixture.identity())
        let restored = try binding(JournalFixture.identity())
        XCTAssertEqual(first.scope, restored.scope)
        XCTAssertNotEqual(first.generation, restored.generation)
        let operation = JournalFixture.operation()
        try store.enqueue(operation, in: first.scope)
        var deliveries = [WriteBinding]()
        var recoveredAt: Date?
        let send: JournalPump.Send = { _, login in
            deliveries.append(login)
            if login == first { throw URLError(.notConnectedToInternet) }
            recoveredAt = Date()
            return NativeResponse(status: 200, body: operation.payload)
        }
        let initial = JournalPump(replay: JournalReplay(store: store, families: [FixtureFamily()]), send: send)
        initial.bind(first)
        await initial.drained()
        let deferred = try XCTUnwrap(store.record(operation.id, in: first.scope))
        let due = try XCTUnwrap(deferred.retryAt)
        initial.bind(nil)

        let disk = JournalStore(directory: store.directory)
        let recovery = JournalPump(replay: JournalReplay(store: disk, families: [FixtureFamily()]), send: send)
        defer { recovery.bind(nil) }
        recovery.bind(restored)
        // No new producer, path change or explicit retry after the relaunch.
        for _ in 0..<250 where recoveredAt == nil { try await Task.sleep(for: .milliseconds(20)) }
        await recovery.drained()
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(recoveredAt), due)
        XCTAssertEqual(deliveries, [first, restored])
        XCTAssertEqual(try disk.record(operation.id, in: restored.scope)?.status, .committed(operation.payload))
    }

    func testUnregisteredOperationBlocksItsOwnStreamAndSurvivesAnOlderClient() async throws {
        let store = JournalFixture.store(self)
        let scope = try WriteScope(JournalFixture.identity())
        let laterFamily = JournalOperation(id: UUID(), family: "future.v2", stream: "watch",
                                           payload: Data("new command".utf8))
        let behind = JournalFixture.operation()
        let unrelated = JournalFixture.operation("collection")
        for operation in [laterFamily, behind, unrelated] { try store.enqueue(operation, in: scope) }
        let replay = JournalReplay(store: store, families: [FixtureFamily()])
        guard case .dispatch(let action) = try await replay.next(in: scope, now: Date()) else { return XCTFail() }
        XCTAssertEqual(action.record.operation, unrelated)
        _ = try await replay.complete(action, response: .init(status: 200, body: unrelated.payload), now: Date())
        guard case .idle(until: nil) = try await replay.next(in: scope, now: Date()) else { return XCTFail() }
        XCTAssertEqual(try store.pending("future.v2", in: scope).map(\.operation), [laterFamily])
        XCTAssertEqual(try store.pending("test", in: scope).map(\.operation), [behind])
        XCTAssertEqual(try store.head(in: scope, now: Date())?.operation, laterFamily)
    }

    func testNewWorkWhileSendingAndManyWakeupsStillHaveOneOrderedDrain() async throws {
        let store = JournalFixture.store(self)
        let binding = try binding(JournalFixture.identity())
        let first = JournalFixture.operation(payload: "first")
        let second = JournalFixture.operation(previous: first.id, payload: "second")
        try store.enqueue(first, in: binding.scope)
        var bodies: [Data] = []
        var gate: CheckedContinuation<Void, Never>?
        let pump = JournalPump(replay: JournalReplay(store: store, families: [FixtureFamily()])) { request, _ in
            guard case .json(let data) = request.body else { throw JournalError.invalidOperation }
            bodies.append(data)
            if data == first.payload { await withCheckedContinuation { gate = $0 } }
            return NativeResponse(status: 200, body: data)
        }
        defer { pump.bind(nil); gate?.resume() }
        pump.bind(binding)
        try await wait { gate != nil }
        try store.enqueue(second, in: binding.scope)
        for _ in 0..<20 { pump.wake() }
        XCTAssertEqual(bodies, [first.payload])
        gate?.resume()
        gate = nil
        await pump.drained()
        XCTAssertEqual(bodies, [first.payload, second.payload])
        XCTAssertTrue(try store.pending("test", in: binding.scope).isEmpty)
    }

    func testProducerTimeoutAndCancellationOnlyStopWaitingForTheDurableAttempt() async throws {
        let store = JournalFixture.store(self)
        let binding = try binding(JournalFixture.identity())
        let operation = JournalFixture.operation(payload: "slow acknowledgement")
        try store.enqueue(operation, in: binding.scope)
        var gate: CheckedContinuation<Void, Never>?
        var sends = 0
        let pump = JournalPump(replay: JournalReplay(store: store, families: [FixtureFamily()])) { _, _ in
            sends += 1
            await withCheckedContinuation { gate = $0 }
            return NativeResponse(status: 200, body: operation.payload)
        }
        defer { pump.bind(nil); gate?.resume() }
        pump.bind(binding)
        try await wait { gate != nil }
        let waiting = Task { await pump.attempted(operation.id) }
        await pump.attempted(operation.id, timeout: .milliseconds(5))
        waiting.cancel()
        await waiting.value
        XCTAssertEqual(try store.record(operation.id, in: binding.scope)?.status, .pending)
        gate?.resume()
        gate = nil
        await pump.drained()
        XCTAssertEqual(sends, 1)
        XCTAssertEqual(try store.record(operation.id, in: binding.scope)?.status, .committed(operation.payload))
    }

    func testChangingAccountWhileResponseIsHeldCannotAcknowledgeOrSendOldWork() async throws {
        let store = JournalFixture.store(self)
        let a = try binding(JournalFixture.identity())
        let b = try binding(JournalFixture.identity(account: JournalFixture.bob))
        let first = JournalFixture.operation(payload: "a1")
        let second = JournalFixture.operation(previous: first.id, payload: "a2")
        let other = JournalFixture.operation(payload: "b")
        try store.enqueue(first, in: a.scope)
        try store.enqueue(second, in: a.scope)
        try store.enqueue(other, in: b.scope)
        var gate: CheckedContinuation<Void, Never>?
        var sent = [Data]()
        var published = [UUID]()
        let pump = JournalPump(replay: JournalReplay(store: store, families: [FixtureFamily()])) { request, live in
            guard case .json(let body) = request.body else { throw JournalError.invalidOperation }
            sent.append(body)
            if sent.count == 1 { await withCheckedContinuation { gate = $0 } }
            XCTAssertEqual(live, body == other.payload ? b : a)
            return NativeResponse(status: 200, body: body)
        }
        pump.didSettle = { record, _ in published.append(record.operation.id) }
        defer { pump.bind(nil); gate?.resume() }
        pump.bind(a)
        try await wait { gate != nil }
        pump.bind(b)
        gate?.resume()
        gate = nil
        await pump.drained()
        XCTAssertEqual(published, [other.id])
        XCTAssertEqual(sent, [first.payload, other.payload])
        XCTAssertEqual(try store.pending("test", in: a.scope).map(\.operation), [first, second])
        pump.bind(a)
        await pump.drained()
        XCTAssertEqual(sent, [first.payload, other.payload, first.payload, second.payload])
        XCTAssertEqual(published, [other.id, first.id, second.id])
    }

    func testAccessRecheckCanFinishTheRefusalWithoutAHotRetryLoop() async throws {
        let store = JournalFixture.store(self)
        let binding = try binding(JournalFixture.identity())
        let operation = JournalFixture.operation()
        try store.enqueue(operation, in: binding.scope)
        var attempts = 0
        var pause: (() -> Void)?
        let pump = JournalPump(replay: JournalReplay(store: store, families: [FixtureFamily()])) { _, _ in
            attempts += 1
            pause?()
            return NativeResponse(status: 403, headers: ["Retry-After": "60"])
        }
        defer { pump.bind(nil) }
        pause = { [weak pump] in pump?.pause() }
        pump.bind(binding)
        await pump.drained()
        pump.bind(binding)
        await pump.drained()
        XCTAssertEqual(attempts, 1)
        let row = try XCTUnwrap(store.record(operation.id, in: binding.scope))
        XCTAssertEqual(row.status, .pending)
        XCTAssertGreaterThan(try XCTUnwrap(row.retryAt).timeIntervalSinceNow, 30)
    }

    func testAnEntirePauseDuringPreparationStillWithdrawsPermissionToSend() async throws {
        let store = JournalFixture.store(self)
        let binding = try binding(JournalFixture.identity())
        let operation = JournalFixture.operation()
        try store.enqueue(operation, in: binding.scope)
        let entered = DispatchSemaphore(value: 0)
        let release = DispatchSemaphore(value: 0)
        // Hold the synchronous preparation on the replay actor. The session
        // can withdraw and restore the same grant during this turn.
        let held = FixtureFamily(beforePreparation: {
            entered.signal()
            guard release.wait(timeout: .now() + 5) == .success else { throw JournalError.unavailable }
        })
        var sends = 0
        let pump = JournalPump(replay: JournalReplay(store: store, families: [held])) { _, _ in
            sends += 1
            return NativeResponse(status: 200, body: operation.payload)
        }
        defer { release.signal(); pump.bind(nil) }
        pump.bind(binding)
        try await wait { entered.wait(timeout: .now()) == .success }
        pump.pause()
        pump.bind(binding)
        release.signal()
        await pump.drained()
        XCTAssertEqual(sends, 0)
        let row = try XCTUnwrap(store.record(operation.id, in: binding.scope))
        XCTAssertEqual(row.status, .pending)
        XCTAssertEqual(row.checkpoint, operation.payload)
        XCTAssertNotNil(row.retryAt)
    }

    func testAConflictBlocksDependentDispatchButNotAnIndependentIntent() async throws {
        let store = JournalFixture.store(self)
        let binding = try binding(JournalFixture.identity())
        let first = JournalFixture.operation(payload: "first")
        let second = JournalFixture.operation(previous: first.id, payload: "dependent")
        let third = JournalFixture.operation(payload: "new")
        for operation in [first, second, third] { try store.enqueue(operation, in: binding.scope) }
        var sent: [Data] = []
        let pump = JournalPump(replay: JournalReplay(store: store, families: [FixtureFamily()])) { request, _ in
            guard case .json(let body) = request.body else { throw JournalError.invalidOperation }
            sent.append(body)
            return NativeResponse(status: body == first.payload ? 409 : 200, body: body)
        }
        pump.bind(binding)
        await pump.drained()
        XCTAssertEqual(sent, [first.payload, third.payload])
        XCTAssertEqual(try store.record(second.id, in: binding.scope)?.status, .conflict)
        XCTAssertEqual(try store.record(third.id, in: binding.scope)?.status, .committed(third.payload))
    }

    private func binding(_ identity: NativeSessionIdentity) throws -> WriteBinding {
        try WriteBinding(scope: WriteScope(identity),
                         generation: .init(operation: UUID(), server: identity.server, account: identity.account, epoch: 1))
    }

    private func wait(_ ready: @MainActor () -> Bool) async throws {
        for _ in 0..<250 {
            if ready() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw JournalError.unavailable
    }
}
#endif
