import Foundation

/// The only values handed to the native diagnostics recorder. A diagnostic
/// cannot carry a path, request, label, error, track ID, position or clock.
public struct PlaybackDiagnostic: Sendable, Equatable, Encodable {
    public enum Phase: String, Sendable, Encodable, CaseIterable {
        case connection, directConnect, directReconnect, directReuse
        case home, homeCapabilities, homeRows, homePlacement
        case libraryList, libraryVisible, libraryReady, libraryPage, librarySync
        case artworkManifest, artworkResolve, artworkQueue, artworkFetch, artworkDecode
        case artworkMemory, artworkDiskRead, artworkDiskWrite
        case playRequest, progressLookup, checkpointWait, ticket, renewal, rangeHeaders, firstMediaData, firstRangeBody, preflight
        case admission, localPreroll, playerReady, loadedRangeProxy, playing, displayReadyProxy, displayedPicture
        case audioActivation, audioInspection
        case bufferingProxy, seek, startSeek, seekPositionProxy, startSeekPositionProxy, sound, playerFailure, interruption, outputChange, mediaReset
    }
    public enum Outcome: String, Sendable, Encodable {
        case completed, cancelled, failed, unsupported, cached, pending, timedOut
    }
    public enum Use: String, Sendable, Encodable { case first, repeatUse }
    public enum BodySize: String, Sendable, Encodable {
        case through4KiB, through64KiB, below1MiB, oneMiB
        init(_ bytes: Int) {
            switch bytes {
            case ...4096: self = .through4KiB
            case ...65536: self = .through64KiB
            case ..<1048576: self = .below1MiB
            default: self = .oneMiB
            }
        }
    }

    public let phase: Phase
    public let outcome: Outcome
    public let engine: NativePlaybackEngine?
    public let elapsedMS: UInt32?
    public let use: Use?
    public let rangeBody: BodySize?
    public let sound: PlaybackSound?
}

/// A synchronous tap, with no history, I/O, tasks or delayed delivery. The
/// recorder installs one callback. Detaching it invalidates outstanding spans.
public final class PlaybackDiagnostics: @unchecked Sendable {
    public typealias Sink = @Sendable (PlaybackDiagnostic) -> Void
    public static let shared = PlaybackDiagnostics()
    public static func install(_ sink: Sink?) { shared.replace(with: sink) }

    public struct Span: Sendable {
        fileprivate let owner: PlaybackDiagnostics
        fileprivate let generation: UInt64
        fileprivate let start: ContinuousClock.Instant
        fileprivate let phase: PlaybackDiagnostic.Phase
        fileprivate let engine: NativePlaybackEngine?
        fileprivate let use: PlaybackDiagnostic.Use?

        public func finish(_ outcome: PlaybackDiagnostic.Outcome = .completed,
                           body: PlaybackDiagnostic.BodySize? = nil) {
            mark(phase, outcome: outcome, body: body)
        }

        /// Separate milestones can share a start, e.g. accepted range headers,
        /// first non-empty delegate data and the entire validated response.
        @discardableResult
        func mark(_ milestone: PlaybackDiagnostic.Phase, engine: NativePlaybackEngine? = nil,
                  outcome: PlaybackDiagnostic.Outcome = .completed, body: PlaybackDiagnostic.BodySize? = nil) -> UInt32 {
            let now = owner.now()
            let elapsed = PlaybackDiagnostics.milliseconds(start.duration(to: now))
            owner.emit(.init(phase: milestone, outcome: Task.isCancelled ? .cancelled : outcome,
                             engine: engine ?? self.engine,
                             elapsedMS: elapsed, use: use, rangeBody: body, sound: nil), at: now, generation: generation)
            return elapsed
        }
    }

    private let lock = NSLock()
    private var sink: Sink?
    private var generation: UInt64 = 1
    private var seen = Set<PlaybackDiagnostic.Phase>()
    private let now: @Sendable () -> ContinuousClock.Instant
    private var limits: [Group: Budget] = [:]

    init(now: @escaping @Sendable () -> ContinuousClock.Instant = { .now }, sink: Sink? = nil) {
        self.now = now
        self.sink = sink
    }

    func replace(with sink: Sink?) {
        lock.withLock {
            generation &+= 1
            self.sink = sink
            seen.removeAll()
            limits.removeAll()
        }
    }

    /// Player controls can show the active item's readiness even when the
    /// recorder is off. A later installation still rejects this old span.
    public func playStart() -> Span {
        lock.withLock {
            Span(owner: self, generation: generation, start: now(), phase: .playRequest, engine: nil,
                 use: seen.insert(.playRequest).inserted ? .first : .repeatUse)
        }
    }

    public func begin(_ phase: PlaybackDiagnostic.Phase, engine: NativePlaybackEngine? = nil,
                      classifyUse: Bool = false) -> Span? {
        lock.withLock {
            guard sink != nil else { return nil }
            let use: PlaybackDiagnostic.Use? = classifyUse ? (seen.insert(phase).inserted ? .first : .repeatUse) : nil
            return Span(owner: self, generation: generation, start: now(), phase: phase, engine: engine, use: use)
        }
    }

    /// A live bridge can outlast the receiver. Capture the installation
    /// at each acquisition. The revision only fences stale callbacks. It
    /// never enters a diagnostic. Zero lets the bridge skip a disabled wait.
    var recordingRevision: UInt64 { lock.withLock { sink == nil ? 0 : generation } }

    func path(_ phase: PlaybackDiagnostic.Phase, milliseconds: UInt32, succeeded: Bool, revision: UInt64) {
        guard revision != 0 else { return }
        emit(.init(phase: phase, outcome: succeeded ? .completed : .failed, engine: nil,
                   elapsedMS: min(milliseconds, 600_000), use: nil, rangeBody: nil, sound: nil),
             at: now(), generation: revision)
    }

    func report(_ phase: PlaybackDiagnostic.Phase, engine: NativePlaybackEngine,
                sound: PlaybackSound, outcome: PlaybackDiagnostic.Outcome = .completed) {
        emit(.init(phase: phase, outcome: outcome, engine: engine, elapsedMS: nil, use: nil, rangeBody: nil, sound: sound),
             at: now(), generation: nil)
    }

    static func milliseconds(_ duration: Duration) -> UInt32 {
        let parts = min(max(duration, .zero), .seconds(600)).components
        return UInt32(parts.seconds * 1_000 + parts.attoseconds / 1_000_000_000_000_000)
    }

    // High fan-out activity (e.g. scrolling a wall of posters) cannot evict
    // playback or sound measurements by consuming their entire rate budget.
    private enum Group: Hashable {
        case artwork(PlaybackDiagnostic.Phase), direct, library, other
        var limit: Int {
            switch self {
            case .artwork, .direct: 4
            case .library: 12
            case .other: 32
            }
        }
    }
    private struct Budget {
        var since: ContinuousClock.Instant
        var sent = 0
    }

    private func emit(_ value: PlaybackDiagnostic, at instant: ContinuousClock.Instant, generation: UInt64?) {
        let callback: Sink? = lock.withLock {
            guard let sink, generation == nil || generation == self.generation else { return nil }
            let group: Group = switch value.phase {
            case .artworkManifest, .artworkResolve, .artworkQueue, .artworkFetch, .artworkDecode,
                 .artworkMemory, .artworkDiskRead, .artworkDiskWrite: .artwork(value.phase)
            case .directReuse: .direct
            case .libraryList, .libraryVisible, .libraryReady, .libraryPage, .librarySync: .library
            default: .other
            }
            var budget = limits[group] ?? Budget(since: instant)
            if budget.since.duration(to: instant) >= .seconds(1) { budget = Budget(since: instant) }
            guard budget.sent < group.limit else { return nil }
            budget.sent += 1
            limits[group] = budget
            return sink
        }
        // A callback may detach itself. Never invoke it under the probe lock.
        callback?(value)
    }
}
