#if os(iOS)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

/// Controlled session answers exercise playback recovery without depending
/// on decoder timing or the simulator's media services.
@MainActor
final class NativeViewingReplayTests: XCTestCase {
    private func start(_ fixture: HintConnection, _ store: JournalStore) throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, journalDirectory: store.directory)
        try owner.start()
        return owner
    }

    private func eventually(_ condition: () throws -> Bool) async throws {
        for _ in 0..<300 {
            if try condition() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("The session or journal did not reach the expected state")
        throw NativeRequestError.notReady
    }

    private func verified(_ owner: NativeAuthorityOwner) async throws -> NativeSessionIdentity {
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
        return try XCTUnwrap(owner.session.state.identity)
    }

    func testLostBeginRestoresUnderVerifiedSavedSessionAndReplaysExactRequestBeforeStop() async throws {
        let store = JournalFixture.store(self)
        let fixture = HintConnection()
        let first = try start(fixture, store)
        let identity = try await verified(first)
        let binding = try first.writes.require(identity)
        let playback = NativePlaybackProgress { operation, binding in
            try first.writes.capture(operation, binding: binding)
        }
        let media = WatchFixture.episode
        let issued = WatchFixture.binding(media, device: identity.deviceID)
        var reachable = false
        var begins = [Data]()
        var observations = [ViewingObservation]()
        fixture.journalAnswer = { path, method, body in
            guard method == "POST" else { return nil }
            if path == "api/v1/watch/viewings" {
                begins.append(try XCTUnwrap(body))
                guard reachable else { throw DirectConnectionHost.Failure.unavailable }
                return try WatchFixture.success(issued)
            }
            guard path == "api/v1/watch/viewings/\(issued.viewing_id)/observations" else { return nil }
            let observation = try JSONDecoder().decode(ViewingObservation.self, from: XCTUnwrap(body))
            observations.append(observation)
            return try WatchFixture.success(WatchFixture.receipt(observation))
        }
        playback.start(media, binding: binding, replay: false, continuing: false)
        playback.observedPlaying()
        try playback.report(.init(positionUS: 12_000_000, durationUS: 90_000_000, terminal: .heartbeat),
                            terminal: .heartbeat)
        try playback.report(.init(positionUS: 17_000_000, durationUS: 90_000_000, terminal: .stop), terminal: .stop)
        try await eventually { try store.pending(OrdinaryViewing.name, in: binding.scope).first?.retryAt != nil }
        first.stop()
        XCTAssertEqual(begins.count, 1)
        XCTAssertTrue(observations.isEmpty)
        let pending = try store.pending(OrdinaryViewing.name, in: binding.scope)
        XCTAssertEqual(pending.count, 2)

        reachable = true
        let restored = try start(fixture, store)
        defer { restored.stop() }
        XCTAssertNil(restored.session.state.identity)
        XCTAssertNil(restored.writes.admitted)
        XCTAssertEqual(begins.count, 1)
        try await restored.reconnect()
        try await eventually { restored.session.state.identity != nil && restored.canBrowse }
        try await eventually { try store.pending(OrdinaryViewing.name, in: binding.scope).isEmpty }
        XCTAssertEqual(begins.count, 2)
        XCTAssertEqual(begins.first, begins.last)
        XCTAssertEqual(observations.map(\.command_id), pending.map { $0.operation.id.journalID })
        XCTAssertEqual(observations.map(\.event_sequence), [1, 2])
        XCTAssertEqual(observations.map(\.position_ms), [12_000, 17_000])
        XCTAssertEqual(observations.map(\.expected_viewing_revision), [issued.revision, issued.revision + 1])
        XCTAssertEqual(observations.map(\.terminal), [.heartbeat, .stop])
    }

    func testOutageWithCachedAccessSavesLocallyAndResumesOnlyAfterReverification() async throws {
        let journal = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try start(fixture, journal)
        defer { owner.stop() }
        let identity = try await verified(owner)
        let binding = try owner.writes.require(identity)
        fixture.unanswered["api/v1/users/me/content-access"] = 1
        owner.driver?.send(.accessStale(epoch: identity.authority.epoch))
        try await eventually {
            if case .failed(.unavailable(_, .unreachable, true, _)) = owner.session.state { return true }
            return false
        }
        XCTAssertTrue(owner.canBrowse)
        XCTAssertEqual(try owner.writes.require(identity), binding)
        let event = WatchFixture.event(terminal: .stop)
        let operation = try event.operation(id: UUID(), previous: nil)
        try owner.writes.capture(operation, binding: binding)
        let disk = JournalStore(directory: journal.directory)
        XCTAssertEqual(try disk.pending(OrdinaryViewing.name, in: binding.scope).map(\.operation), [operation])
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)

        // The lifecycle retries the unanswered verification. No journal
        // wake or second producer call should be necessary.
        try await eventually { try disk.record(operation.id, in: binding.scope)?.status.settled == true }
        XCTAssertEqual(try owner.writes.require(identity), binding)
        XCTAssertEqual(fixture.begins.map(\.command_id), [event.beginID.journalID])
        XCTAssertEqual(fixture.progressWrites.map(\.command_id), [operation.id.journalID])
        XCTAssertEqual(fixture.progressWrites.first?.terminal, .stop)
        XCTAssertTrue(try disk.pending(OrdinaryViewing.name, in: binding.scope).isEmpty)
    }

    func testAccessRefusalDuringPlaybackCannotResumeAnOldGrantOnTheSameConnection() async throws {
        let store = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try start(fixture, store)
        defer { owner.stop() }
        let identity = try await verified(owner)
        let binding = try owner.writes.require(identity)
        var attempts = 0
        fixture.api.policyRevision = 2
        fixture.journalAnswer = { path, _, _ in
            guard path == "api/v1/watch/viewings" else { return nil }
            attempts += 1
            return NativeResponse(status: 403)
        }
        let operation = try WatchFixture.event().operation(id: UUID(), previous: nil)
        try owner.writes.capture(operation, binding: binding)
        try await eventually { owner.session.state.identity?.access.policyRevision == 2 && owner.canBrowse }
        let current = try XCTUnwrap(owner.session.state.identity)
        let newGrant = try owner.writes.require(current)
        XCTAssertNotEqual(binding.scope, newGrant.scope)
        XCTAssertThrowsError(try owner.writes.require(identity))
        XCTAssertThrowsError(try owner.writes.capture(JournalFixture.operation(), binding: binding))
        owner.writes.pump.wake()
        await owner.progressWritten()
        XCTAssertEqual(attempts, 1)
        XCTAssertEqual(try store.pending(OrdinaryViewing.name, in: binding.scope).map(\.operation), [operation])
        XCTAssertTrue(try store.pending(OrdinaryViewing.name, in: newGrant.scope).isEmpty)
    }
}
#endif
