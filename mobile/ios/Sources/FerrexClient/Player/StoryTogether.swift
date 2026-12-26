import Foundation
import FerrexFoundation

/// The ordinary party remains paused. Only this short-lived decoder follows
/// a second timeline, on the same server clock used by the party.
@MainActor
final class StoryTogether {
    enum Command: Equatable {
        case wait
        case play(start: Bool, seekMS: UInt64?)
        case stop
    }

    let room: StoryRoom
    private let connection: StoryConnection
    private var id: UUID?
    private var began: ContinuousClock.Instant?
    private var loaded: ContinuousClock.Instant?
    private var lastReply: ContinuousClock.Instant?
    private var reel: StoryReel?
    private var startUS: UInt64?
    private var started = false
    private var corrected: ContinuousClock.Instant?
    private var ended = false

    init(_ room: StoryRoom, connection: StoryConnection) {
        self.room = room
        self.connection = connection
    }

    /// One join can outlive Back. Keep just its receipt alive, so even that
    /// vote is withdrawn immediately once the server gives it an identifier.
    func prepare(source: StorySource, position: UInt64, selection: StoryMode) async throws -> StoryReel? {
        try Task.checkCancellation()
        guard !ended, began == nil else { throw NativeRequestError.stale }
        began = .now
        let join = Task { @MainActor [connection, room] in
            try await connection.joinStory(room, source: source, position: position, selection: selection)
        }
        var answer = try await join.value
        id = answer.id
        if ended || Task.isCancelled { end(); throw CancellationError() }
        lastReply = .now
        while !expired {
            switch answer.phase {
            case .loading:
                loaded = .now
                reel = answer.reel
                return reel
            case .noMatch: return nil
            case .waiting, .preparing: break
            case .playing, .ended: throw NativeRequestError.stale
            }
            try await Task.sleep(for: .milliseconds(400))
            guard let id, !expired else { throw NativeRequestError.stale }
            answer = try await connection.updateStory(room, id: id, .poll)
            guard !expired else { throw NativeRequestError.stale }
            lastReply = .now
        }
        throw NativeRequestError.stale
    }

    var expired: Bool {
        guard !ended else { return true }
        let now = ContinuousClock.now
        if let lastReply, now - lastReply >= .seconds(7) { return true }
        if let loaded { return !started && now - loaded >= .seconds(40) }
        return began.map { now - $0 >= .seconds(200) } ?? false
    }

    func heartbeat(ready: Bool) async throws {
        guard !expired, let id, let reel else { throw NativeRequestError.stale }
        // Loading uses a live vote. A poll withdraws the previous vote
        // when this decoder has to buffer again.
        let signal = ready && startUS == nil
        let answer = try await connection.updateStory(room, id: id, signal ? .ready : .poll)
        guard !expired, answer.reel == reel, answer.phase == .loading || answer.phase == .playing,
              startUS == nil || startUS == answer.start_us else { throw NativeRequestError.stale }
        if answer.phase == .playing && startUS == nil && !signal { throw NativeRequestError.stale }
        startUS = answer.start_us
        lastReply = .now
    }

    func command(serverUS: UInt64, actualMS: UInt64, running: Bool) -> Command {
        guard !expired, let reel else { return .stop }
        guard let startUS, serverUS >= startUS else {
            return running || started ? .stop : .wait
        }
        let expected = (serverUS - startUS) / 1_000
        guard expected < reel.duration_ms else { return .stop }
        var seek: UInt64?
        let now = ContinuousClock.now
        if max(actualMS, expected) - min(actualMS, expected) > 350,
           corrected.map({ now - $0 >= .seconds(2) }) ?? true {
            corrected = now
            seek = expected
        }
        defer { started = true }
        return .play(start: !started, seekMS: seek)
    }

    func end() {
        ended = true
        guard let id else { return }
        self.id = nil
        Task { @MainActor [connection, room] in
            _ = try? await connection.updateStory(room, id: id, .leave)
        }
    }
}
