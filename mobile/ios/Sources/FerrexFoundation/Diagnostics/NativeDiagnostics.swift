import Foundation

/// There is deliberately no string, error, URL, metadata dictionary, or
/// append-raw path. Only reviewed events and playback facts can enter the log.
public enum NativeDiagnosticEvent: String, CaseIterable, Sendable {
    case launched, foreground, background, crashReported
    case connecting, connected, unavailable, networkOffline, networkDenied, proxyChanged
    case secureStorageUnavailable, accessRefused, clockMismatch, sessionExpired, signedOut
    case signingIn, signInRefused, pinSignIn, pinSetup, pinRecovery, tvSetup, tvReview
    case tvDecisionSent, tvDecisionUnknown, tvRejected, tvExpired
    case linkReceived, linkRejected, linkOpened, linkCancelled
    case requestRefused, requestLimited, requestFailed, requestInterrupted
    case playbackResolving, playbackLoading, playbackPlaying, playbackPaused, playbackBuffering
    case playbackFailed, playbackStopped

    public var playback: Bool {
        switch self {
        case .playbackResolving, .playbackLoading, .playbackPlaying, .playbackPaused,
             .playbackBuffering, .playbackFailed, .playbackStopped: true
        default: false
        }
    }

    enum Level: String { case info, warning, error }
    var level: Level {
        switch self {
        case .networkOffline, .networkDenied, .proxyChanged, .sessionExpired, .accessRefused, .signInRefused,
             .pinRecovery, .tvDecisionUnknown, .tvRejected, .tvExpired, .linkRejected, .requestRefused,
             .requestLimited, .requestInterrupted, .playbackBuffering: .warning
        case .secureStorageUnavailable, .unavailable, .clockMismatch, .requestFailed, .playbackFailed, .crashReported: .error
        default: .info
        }
    }

    public static func session(_ state: NativeSessionState) -> Self? {
        switch state {
        case .idle, .noServer: nil
        case .connecting: .connecting
        case .authenticating: .signingIn
        case .ready: .connected
        case .signedOut: .signedOut
        case .expired: .sessionExpired
        case .failed(let failure):
            switch failure {
            case .connection, .unavailable: .unavailable
            case .networkUnavailable: .networkOffline
            case .localNetworkDenied: .networkDenied
            case .proxyChanged: .proxyChanged
            case .backgrounded: .background
            case .secureStorageUnavailable: .secureStorageUnavailable
            case .accessRejected: .accessRefused
            case .clockMismatch: .clockMismatch
            }
        }
    }

    public static func response(status: Int) -> Self? {
        switch status {
        case 429: .requestLimited
        case 400...499: .requestRefused
        case 500...599: .requestFailed
        default: nil
        }
    }
}

/// Only the numeric release fields from our own bundle are admitted.
/// Device names, account and server hashes and network configuration are
/// absent from the schema, including on error paths.
public struct NativeDiagnosticBuild: Equatable, Encodable, Sendable {
    public let version: String?
    public let build: UInt32?
    public let osMajor: UInt8?

    public init(version: String?, build: String?, osMajor: Int) {
        self.version = version.flatMap(Self.release)
        self.build = build.flatMap { value in
            guard value.utf8.count <= 9, let n = UInt32(value), String(n) == value else { return nil }
            return n
        }
        self.osMajor = UInt8(exactly: osMajor)
    }

    private static func release(_ value: String) -> String? {
        guard value.utf8.count <= 17 else { return nil }
        let parts = value.split(separator: ".", omittingEmptySubsequences: false)
        guard (2...3).contains(parts.count), parts.allSatisfy({ part in
            guard let n = UInt16(part) else { return false }
            return String(n) == part
        }) else { return nil }
        return value
    }
}

public struct NativeDiagnosticCounts: Equatable, Encodable, Sendable {
    public let app: Int
    public let playback: Int
    public let playbackWarnings: Int
    public let playbackErrors: Int
    public let crashes: Int
}

public struct NativeDiagnosticSnapshot: Sendable {
    let build: NativeDiagnosticBuild
    let app: [NativeDiagnosticEvent]
    let playback: [NativePlaybackRecord]

    public var counts: NativeDiagnosticCounts {
        NativeDiagnosticCounts(app: app.count, playback: playback.count,
            playbackWarnings: playback.filter { $0.level == .warning }.count,
            playbackErrors: playback.filter { $0.level == .error }.count,
            crashes: app.filter { $0 == .crashReported }.count)
    }

    /// Rebuild every export from the typed snapshot. No directory, log file,
    /// cache or prior export is copied into it.
    func files() throws -> [(String, Data)] {
        struct Manifest: Encodable {
            let schema = 2
            let platform = "ios"
            let release: NativeDiagnosticBuild
            let events: NativeDiagnosticCounts
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .prettyPrinted]
        let summary = counts
        let manifest = try encoder.encode(Manifest(release: build, events: summary))
        let notes = """
        Ferrex iOS diagnostics
        Version \(build.version ?? "unknown"), build \(build.build.map(String.init) ?? "unknown")
        iOS major version \(build.osMajor.map(String.init) ?? "unknown")
        App events \(summary.app)
        Playback events \(summary.playback)
        Playback warnings \(summary.playbackWarnings)
        Playback errors \(summary.playbackErrors)
        Crash signals \(summary.crashes)
        Events are in recording order. Measurements use elapsed milliseconds, size buckets and audio state.
        No identifiers, wall times, paths or crash reports are included.
        """
        func render(_ events: [NativeDiagnosticEvent]) -> Data {
            Data(events.map { "\($0.level.rawValue) \($0.rawValue)\n" }.joined().utf8)
        }
        let player = playback.map { "\($0.level.rawValue) \($0.message)\n" }.joined()
        return [("manifest.json", manifest), ("diagnostics.txt", Data(notes.utf8)),
                ("logs/diagnostic-log.txt", render(app)), ("logs/playback-log.txt", Data(player.utf8))]
    }

    public func archive() throws -> Data { try DiagnosticArchive.make(files()) }
}

/// Phone events and the chattier playback events have independent bounds,
/// as on Android. No event history is written to disk between launches.
/// System callbacks and player observations can arrive on different threads.
/// All mutable fields are protected by the same lock. Only closed event values
/// are stored. The lock never covers a callback, file write or encoding.
public final class NativeDiagnostics: @unchecked Sendable {
    private struct Buffer<Element: Sendable> {
        let limit: Int
        private var values: [Element] = []
        private var next = 0

        init(_ limit: Int) { self.limit = limit }

        mutating func add(_ event: Element) {
            if values.count < limit { values.append(event) }
            else {
                values[next] = event
                next = (next + 1) % limit
            }
        }

        var ordered: [Element] {
            Array(values[next...]) + values[..<next]
        }
    }

    private let build: NativeDiagnosticBuild
    private let lock = NSLock()
    private var app = Buffer<NativeDiagnosticEvent>(500)
    private var playback = Buffer<NativePlaybackRecord>(3_600)
    private var generation: UInt64 = 0
    private var phase: NativeDiagnosticEvent?

    public init(build: NativeDiagnosticBuild) { self.build = build }

    public func record(_ event: NativeDiagnosticEvent) {
        record(event, generation: nil)
    }

    /// Capture before an asynchronous request. Its reply must not repopulate
    /// a cleared log or add events to the next login's recording.
    public func eventReceiver() -> @Sendable (NativeDiagnosticEvent) -> Void {
        let current = lock.withLock { generation }
        return { [weak self] event in self?.record(event, generation: current) }
    }

    private func record(_ event: NativeDiagnosticEvent, generation expected: UInt64?) {
        lock.withLock {
            if let expected, expected != generation { return }
            if event.playback { playback.add(.transition(event)) }
            else { app.add(event) }
        }
    }

    /// Direct recording and the live observer share one bounded playback log.
    public func recordPlayback(_ value: PlaybackDiagnostic) {
        recordPlayback(value, generation: lock.withLock { generation })
    }

    /// Retire observers as well as queued deliveries when the user clears
    /// diagnostics or the verified login changes.
    public func playbackReceiver() -> @Sendable (PlaybackDiagnostic) -> Void {
        let current = lock.withLock { generation }
        return { [weak self] value in self?.recordPlayback(value, generation: current) }
    }

    private func recordPlayback(_ value: PlaybackDiagnostic, generation expected: UInt64) {
        guard let measurement = NativePlaybackMeasurement(value) else { return }
        lock.withLock {
            guard generation == expected else { return }
            playback.add(.measurement(measurement))
        }
    }

    /// Repeated access leases have new timestamps and the same phase.
    public func session(_ state: NativeSessionState) {
        let next = NativeDiagnosticEvent.session(state)
        lock.withLock {
            if let next, phase != next { app.add(next) }
            phase = next
        }
    }

    public func snapshot() -> NativeDiagnosticSnapshot {
        lock.withLock { NativeDiagnosticSnapshot(build: build, app: app.ordered, playback: playback.ordered) }
    }

    public func clear() {
        lock.withLock {
            generation &+= 1
            app = Buffer(500)
            playback = Buffer(3_600)
            phase = nil
        }
    }
}
