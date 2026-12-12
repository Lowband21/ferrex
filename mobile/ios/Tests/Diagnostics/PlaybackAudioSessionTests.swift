import Foundation
import XCTest
@testable import FerrexFoundation

final class PlaybackAudioSessionTests: XCTestCase {
    @MainActor
    func testActivationRefusalIsRecoverableAndErrorPayloadCannotLeaveThePort() async throws {
        let port = ControlledAudio()
        let session = PlaybackAudioSession(port)
        XCTAssertEqual(port.calls, [])
        port.failure = AudioSessionFailure.configuration
        XCTAssertFalse(session.activate(engine: .primary))
        XCTAssertEqual(session.state, .configurationFailed)
        port.failure = NSError(domain: "https://private.invalid/token", code: 404,
                               userInfo: [NSLocalizedDescriptionKey: "Bearer personal Library headphones"])
        XCTAssertFalse(session.activate(engine: .primary))
        var sound = PlaybackSound()
        session.sample(into: &sound)
        XCTAssertEqual(sound.session, .activationFailed)
        XCTAssertEqual(sound.outputPresent, true)
        XCTAssertEqual(sound.outputVolumeZero, true)
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(sink: { input.accept($0) })
        probes.report(.sound, engine: .primary, sound: sound, outcome: .failed)
        let json = try JSONEncoder().encode(input.events)
        let event = try XCTUnwrap((JSONSerialization.jsonObject(with: json) as? [[String: Any]])?.first)
        XCTAssertEqual(Set(event.keys), ["phase", "engine", "outcome", "sound"])
        let encoded = String(decoding: json, as: UTF8.self)
        for secret in ["https", "private", "token", "404", "Bearer", "personal", "Library", "headphones"] {
            XCTAssertFalse(encoded.contains(secret))
        }
        port.failure = nil
        XCTAssertTrue(session.activate(engine: .primary))
        XCTAssertTrue(session.activate(engine: .primary))
        session.release()
        XCTAssertEqual(port.calls, ["activate", "activate", "activate", "deactivate"])
    }

    @MainActor
    func testExplicitPlayAfterUnpairedInterruptionMustAskTheSystemAgain() async {
        let port = ControlledAudio()
        let session = PlaybackAudioSession(port)
        XCTAssertTrue(session.activate(engine: .primary))
        session.interruption(began: true)
        XCTAssertFalse(session.activate(engine: .primary))
        session.userRequestedPlayback()
        XCTAssertEqual(port.calls, ["activate"])
        port.failure = AudioSessionFailure.activation
        XCTAssertFalse(session.activate(engine: .primary))
        XCTAssertEqual(session.state, .activationFailed)
        port.failure = nil
        XCTAssertTrue(session.activate(engine: .primary))
        session.interruption(began: false)
        XCTAssertEqual(session.state, .activated)
        session.interruption(began: true)
        session.release()
        XCTAssertEqual(session.state, .idle)
        XCTAssertEqual(port.calls, ["activate", "activate", "activate"])
    }

    @MainActor
    func testOnlyRealActivationAttemptsAreTimed() async {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let port = ControlledAudio()
        port.onActivate = { input.advance(by: .milliseconds(75)) }
        let session = PlaybackAudioSession(port)
        port.failure = AudioSessionFailure.activation
        XCTAssertFalse(session.activate(engine: .local, probes: probes))
        port.failure = nil
        XCTAssertTrue(session.activate(engine: .local, probes: probes))
        XCTAssertTrue(session.activate(engine: .local, probes: probes))
        session.interruption(began: true)
        XCTAssertFalse(session.activate(engine: .local, probes: probes))
        XCTAssertEqual(input.events.map(\.phase), [.audioActivation, .audioActivation])
        XCTAssertEqual(input.events.map(\.elapsedMS), [75, 75])
        XCTAssertEqual(input.events.map(\.outcome), [.failed, .completed])
        XCTAssertEqual(input.events.map(\.engine), [.local, .local])
    }

    @MainActor
    func testInterruptionAndResetRequireNewActivation() async {
        let port = ControlledAudio()
        let session = PlaybackAudioSession(port)
        XCTAssertTrue(session.activate(engine: .primary))
        session.interruption(began: true)
        XCTAssertFalse(session.activate(engine: .primary))
        XCTAssertEqual(session.state, .interrupted)
        session.interruption(began: false)
        XCTAssertEqual(port.calls, ["activate"])
        XCTAssertTrue(session.activate(engine: .primary))
        session.reset()
        XCTAssertEqual(session.state, .reset)
        XCTAssertTrue(session.activate(engine: .primary))
        XCTAssertEqual(port.calls, ["activate", "activate", "activate"])
    }
}

@MainActor
private final class ControlledAudio: NativeAudioSessionPort {
    let output = AudioOutput(present: true, volumeZero: true)
    var calls: [String] = []
    var failure: (any Error)?
    var onActivate: (() -> Void)?
    func activatePlayback() throws {
        calls.append("activate")
        onActivate?()
        if let failure { throw failure }
    }
    func deactivate() { calls.append("deactivate") }
}
