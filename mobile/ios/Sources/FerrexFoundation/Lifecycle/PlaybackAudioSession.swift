import Foundation

/// Only these primitives cross the system audio boundary.
struct AudioOutput: Equatable, Sendable {
    var present: Bool?
    var volumeZero: Bool?
}

@MainActor
protocol NativeAudioSessionPort: AnyObject {
    func activatePlayback() throws
    func deactivate()
    var output: AudioOutput { get }
}

enum AudioSessionFailure: Error { case configuration, activation }

/// Never configure on launch or authorization. A refused activation leaves the
/// item paused and retryable, including after an interrupted automatic resume.
@MainActor
final class PlaybackAudioSession {
    private let port: any NativeAudioSessionPort
    private(set) var state: PlaybackSound.Session = .idle
    init(_ port: any NativeAudioSessionPort) { self.port = port }

    func activate(engine: NativePlaybackEngine, probes: PlaybackDiagnostics = .shared) -> Bool {
        if state == .activated { return true }
        guard state != .interrupted else { return false }
        // Time only real system calls. Reusing an already active session
        // does not amount to a second successful activation.
        let probe = probes.begin(.audioActivation, engine: engine)
        defer { probe?.finish(state == .activated ? .completed : .failed) }
        do {
            try port.activatePlayback()
            state = .activated
            return true
        } catch AudioSessionFailure.configuration {
            state = .configurationFailed
        } catch {
            state = .activationFailed
        }
        return false
    }

    func interruption(began: Bool) {
        if began { state = .interrupted }
        else if state == .interrupted { state = .idle }
    }

    /// Some system interruptions have no corresponding end notification.
    /// An explicit Play may ask the system again. This neither activates the
    /// session nor permits an unrequested automatic resume.
    func userRequestedPlayback() {
        if state == .interrupted { state = .idle }
    }

    func reset() { state = .reset }

    func release() {
        if state == .activated { port.deactivate() }
        state = .idle
    }

    func sample(into sound: inout PlaybackSound) {
        let output = port.output
        sound.session = state
        sound.outputPresent = output.present
        sound.outputVolumeZero = output.volumeZero
    }
}
