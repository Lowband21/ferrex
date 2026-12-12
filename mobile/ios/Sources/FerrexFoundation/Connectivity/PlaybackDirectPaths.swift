import Foundation
import FerrexConnectFfi

/// One bridge only. The transport callback can run on either worker thread.
/// Never touch the actor, the profile, or an HTTP request on this path.
final class PlaybackDirectPaths: DirectPathObserver, @unchecked Sendable {
    private let lock = NSLock()
    private var probes: PlaybackDiagnostics?
    private let reconnecting: Bool

    init(probes: PlaybackDiagnostics = .shared, reconnecting: Bool) {
        self.probes = probes
        self.reconnecting = reconnecting
    }

    func invalidate() { lock.withLock { probes = nil } }

    func recordingRevision() -> UInt64 {
        lock.withLock { probes }?.recordingRevision ?? 0
    }

    func observed(revision: UInt64, usage: DirectPathUse, millis: UInt32, succeeded: Bool) {
        guard let current = lock.withLock({ probes }) else { return }
        let phase: PlaybackDiagnostic.Phase = switch usage {
        case .dial: reconnecting ? .directReconnect : .directConnect
        case .redial: .directReconnect
        case .reuse: .directReuse
        }
        current.path(phase, milliseconds: millis, succeeded: succeeded, revision: revision)
    }
}
