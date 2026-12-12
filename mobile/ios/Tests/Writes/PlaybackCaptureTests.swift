#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class PlaybackCaptureTests: XCTestCase {
    private typealias Sample = NativePlaybackProgress.Sample

    private func binding(_ identity: NativeSessionIdentity) throws -> WriteBinding {
        try WriteBinding(scope: WriteScope(identity),
                         generation: .init(operation: UUID(), server: identity.server, account: identity.account, epoch: 1))
    }

    func testZeroReplacementAndUnknownClocksNeverClearResumeButEOFStillCompletes() async throws {
        XCTAssertNil(Sample(positionUS: 999, durationUS: 20_000_000, terminal: .heartbeat))
        XCTAssertNil(Sample(positionUS: 400_000, durationUS: nil, terminal: .stop))
        XCTAssertNil(Sample(positionUS: 1_000_000, durationUS: 0, terminal: .heartbeat))
        XCTAssertEqual(Sample(positionUS: 20_300_000, durationUS: 20_000_000, terminal: .stop)?.positionMS, 20_000)
        XCTAssertEqual(Sample(positionUS: 0, durationUS: 20_000_000, terminal: .eof)?.positionMS, 20_000)
        let eof = try XCTUnwrap(Sample(positionUS: 0, durationUS: nil, terminal: .eof))
        XCTAssertNil(eof.durationMS)
        let binding = try binding(JournalFixture.identity())
        var events = [ViewingEvent]()
        let player = NativePlaybackProgress { operation, _ in
            events.append(try JSONDecoder().decode(ViewingEvent.self, from: operation.payload))
        }
        player.start(WatchFixture.movie, binding: binding, replay: false, continuing: false)
        XCTAssertFalse(try player.report(nil, terminal: .stop))
        player.start(WatchFixture.movie, binding: binding, replay: false, continuing: false)
        XCTAssertTrue(try player.report(eof, terminal: .eof))
        XCTAssertFalse(try player.report(eof, terminal: .stop))
        XCTAssertEqual(events.map(\.terminal), [.eof])
        XCTAssertEqual(events.first?.positionMS, 0)
    }

    func testSeekAloneCannotCountACompletionOrReplaceAnEarlierConfirmedClock() async throws {
        let binding = try binding(JournalFixture.identity())
        var events = [ViewingEvent]()
        let player = NativePlaybackProgress { operation, _ in
            events.append(try JSONDecoder().decode(ViewingEvent.self, from: operation.payload))
        }
        let seek = Sample(positionUS: 89_000_000, durationUS: 90_000_000, terminal: .heartbeat)
        player.start(WatchFixture.movie, binding: binding, replay: false, continuing: false)
        XCTAssertFalse(try player.report(seek, terminal: .heartbeat))
        XCTAssertFalse(try player.report(seek, terminal: .stop))
        XCTAssertTrue(events.isEmpty)

        player.start(WatchFixture.movie, binding: binding, replay: false, continuing: false)
        player.observedPlaying()
        let actual = Sample(positionUS: 15_000_000, durationUS: 90_000_000, terminal: .heartbeat)
        XCTAssertTrue(try player.report(actual, terminal: .heartbeat))
        player.start(WatchFixture.movie, binding: binding, replay: false, continuing: true)
        XCTAssertFalse(try player.report(seek, terminal: .heartbeat))
        XCTAssertTrue(try player.report(seek, terminal: .stop))
        XCTAssertEqual(events.map(\.positionMS), [15_000, 15_000])
        XCTAssertEqual(events.map(\.terminal), [.heartbeat, .stop])
    }

    func testOfflineParkAndEngineFallbackPreserveOrderAfterFailedLocalCommit() async throws {
        let store = JournalFixture.store(self)
        let binding = try binding(JournalFixture.identity())
        var fail = false
        let player = NativePlaybackProgress { operation, captured in
            if fail { throw JournalError.full }
            try store.enqueue(operation, in: captured.scope)
        }
        player.start(WatchFixture.episode, binding: binding, replay: true, continuing: false)
        player.observedPlaying()
        let first = Sample(positionUS: 40_000_000, durationUS: 70_000_000, terminal: .heartbeat)
        XCTAssertTrue(try player.report(first, terminal: .heartbeat))
        fail = true
        XCTAssertThrowsError(try player.report(first, terminal: .heartbeat))
        fail = false
        player.start(WatchFixture.episode, binding: binding, replay: false, continuing: true)
        player.observedPlaying()
        // A deliberate seek backwards is still a newer observation.
        let seek = Sample(positionUS: 23_000_000, durationUS: 70_000_000, terminal: .heartbeat)
        XCTAssertTrue(try player.report(seek, terminal: .heartbeat))
        XCTAssertTrue(try player.report(nil, terminal: .stop))
        XCTAssertFalse(try player.report(seek, terminal: .stop))
        let rows = try JournalStore(directory: store.directory).pending(OrdinaryViewing.name, in: binding.scope)
        let events = try rows.map { try JSONDecoder().decode(ViewingEvent.self, from: $0.operation.payload) }
        XCTAssertEqual(events.map(\.sequence), [1, 2, 3])
        XCTAssertEqual(events.map(\.positionMS), [40_000, 23_000, 23_000])
        XCTAssertEqual(events.map(\.terminal), [.heartbeat, .heartbeat, .stop])
        XCTAssertTrue(events.allSatisfy(\.replayFromBeginning))
        XCTAssertEqual(Set(events.map(\.beginID)).count, 1)
        XCTAssertEqual(Set(events.map(\.generation)).count, 1)
        XCTAssertNil(rows.first?.operation.previous)
        XCTAssertEqual(rows.dropFirst().compactMap(\.operation.previous), rows.dropLast().map(\.operation.id))
    }

    func testRetirementAndChangesOfGrantCannotContinueTheOldViewing() async throws {
        let a = try binding(JournalFixture.identity())
        let b = try binding(JournalFixture.identity(policy: 2))
        var bindings = [WriteBinding]()
        var events = [ViewingEvent]()
        let player = NativePlaybackProgress { operation, captured in
            bindings.append(captured)
            events.append(try JSONDecoder().decode(ViewingEvent.self, from: operation.payload))
        }
        let sample = Sample(positionUS: 20_000_000, durationUS: 40_000_000, terminal: .heartbeat)
        player.start(WatchFixture.movie, binding: a, replay: false, continuing: false)
        player.observedPlaying()
        XCTAssertTrue(try player.report(sample, terminal: .heartbeat))
        player.start(WatchFixture.movie, binding: b, replay: true, continuing: true)
        player.observedPlaying()
        XCTAssertFalse(try player.report(nil, terminal: .heartbeat))
        XCTAssertTrue(try player.report(sample, terminal: .heartbeat))
        player.reset()
        XCTAssertFalse(try player.report(sample, terminal: .stop))
        XCTAssertEqual(bindings, [a, b])
        XCTAssertEqual(events.map(\.sequence), [1, 1])
        XCTAssertEqual(Set(events.map(\.beginID)).count, 2)
    }
}
#endif
