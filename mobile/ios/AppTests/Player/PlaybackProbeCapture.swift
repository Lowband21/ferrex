import Foundation
import FerrexFoundation

/// Temporary sink for the isolated client test host. Disable it on every exit.
final class PlaybackProbeCapture: @unchecked Sendable {
    private let lock = NSLock()
    private var observations: [PlaybackDiagnostic] = []

    var events: [PlaybackDiagnostic] { lock.withLock { observations } }

    func start() {
        PlaybackDiagnostics.install { [weak self] value in self?.append(value) }
    }

    func stop() { PlaybackDiagnostics.install(nil) }

    private func append(_ event: PlaybackDiagnostic) {
        lock.withLock { observations.append(event) }
    }
}
