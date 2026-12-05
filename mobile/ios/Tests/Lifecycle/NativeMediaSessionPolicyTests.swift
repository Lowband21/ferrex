#if os(iOS)
import AVFoundation
import Foundation
import MediaPlayer
import XCTest
@testable import FerrexFoundation

/// The media session follows iOS conventions with the Android phone's
/// behaviour: the audio session starts with playback, an interruption or an
/// output loss pauses, the system decides when to resume, and lock-screen
/// commands depend on the lease alone. Injected events and a recording audio
/// session: this is not evidence of a physical route, call or lock screen.
@MainActor
final class NativeMediaSessionPolicyTests: XCTestCase {
    func testStartingNeverActivatesTheAudioSessionAndPlaybackDoes() throws {
        let audio = RecordingAudioSession()
        let media = NativeMediaSession(player: AVPlayer(), audio: audio, command: { _ in }, observation: { _ in })
        try media.start(observeSystemEvents: true)
        defer { media.stop() }
        XCTAssertEqual(audio.calls, [], "launch would stop the user's music")
        authorize(media)
        XCTAssertEqual(audio.calls, [], "a verified lease is not playback")
        media.activateForPlayback()
        media.activateForPlayback()
        XCTAssertEqual(audio.calls, ["activate"])
        media.clearPresentation(releasingAudio: false) // one item replacing another
        XCTAssertEqual(audio.calls, ["activate"])
        media.clearPresentation()
        XCTAssertEqual(audio.calls, ["activate", "deactivate"])
    }

    func testInterruptionPausesAndResumesOnlyWhenTheSystemSaysSo() throws {
        let audio = RecordingAudioSession()
        var commands: [NativeMediaSession.Command] = []
        let media = NativeMediaSession(player: AVPlayer(), audio: audio,
                                       command: { commands.append($0) }, observation: { _ in })
        try media.start(observeSystemEvents: true)
        defer { media.stop() }
        authorize(media)
        report(media, playing: true)
        media.activateForPlayback()
        // The system's own notification, with its primitive payload.
        NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil,
            userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue])
        XCTAssertEqual(commands, [.pause])
        NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil,
            userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.ended.rawValue,
                       AVAudioSessionInterruptionOptionKey: AVAudioSession.InterruptionOptions.shouldResume.rawValue])
        XCTAssertEqual(commands, [.pause, .play])
        media.activateForPlayback()
        XCTAssertEqual(audio.calls, ["activate", "activate"], "the system deactivated the session; playback activates it again")
        // Ended without shouldResume: it stays paused.
        report(media, playing: true)
        media.interruption(began: true, shouldResume: false)
        media.interruption(began: false, shouldResume: false)
        XCTAssertEqual(commands, [.pause, .play, .pause])
        // Interrupted while paused: never resumes on its own.
        report(media, playing: false)
        media.interruption(began: true, shouldResume: false)
        media.interruption(began: false, shouldResume: true)
        XCTAssertEqual(commands, [.pause, .play, .pause, .pause])
        // Nothing to pause without a lease.
        media.clearPresentation()
        media.interruption(began: true, shouldResume: false)
        XCTAssertEqual(commands, [.pause, .play, .pause, .pause])
    }

    func testOutputLossPausesAndOtherRouteChangesKeepPlaying() throws {
        var commands: [NativeMediaSession.Command] = []
        let media = NativeMediaSession(player: AVPlayer(), audio: RecordingAudioSession(),
                                       command: { commands.append($0) }, observation: { _ in })
        try media.start(observeSystemEvents: true)
        defer { media.stop() }
        authorize(media)
        report(media, playing: true)
        media.routeChanged(.newDeviceAvailable) // AirPods connected
        media.routeChanged(.categoryChange)
        media.routeChanged(.override)
        XCTAssertEqual(commands, [])
        NotificationCenter.default.post(name: AVAudioSession.routeChangeNotification, object: nil,
            userInfo: [AVAudioSessionRouteChangeReasonKey: AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue])
        XCTAssertEqual(commands, [.pause], "losing the output must not continue aloud on the speaker")
    }

    func testMediaServicesResetReleasesTheItemNotTheLease() throws {
        let audio = RecordingAudioSession()
        let media = NativeMediaSession(player: AVPlayer(), audio: audio, command: { _ in }, observation: { _ in })
        var resets = 0
        var revokes = 0
        try media.start(observeSystemEvents: false) // starting stops (and revokes) any earlier run first
        defer { media.stop() }
        media.onMediaServicesReset = { resets += 1 }
        media.beforeRevoke = { revokes += 1 }
        authorize(media)
        media.activateForPlayback()
        media.mediaServicesReset()
        XCTAssertEqual(resets, 1)
        XCTAssertEqual(revokes, 0, "a media services reset is not a loss of authority")
        media.activateForPlayback()
        XCTAssertEqual(audio.calls, ["activate", "activate"], "the next playback configures the session again")
    }

    func testRemoteCommandsDependOnTheLeaseAlone() throws {
        var commands: [NativeMediaSession.Command] = []
        let media = NativeMediaSession(player: AVPlayer(), audio: RecordingAudioSession(),
                                       command: { commands.append($0) }, observation: { _ in })
        try media.start(observeSystemEvents: false)
        defer { media.stop() }
        media.perform(.play)
        XCTAssertEqual(commands, [], "a command without a lease was accepted")
        authorize(media)
        report(media, playing: true, positionUS: 100_000_000, durationUS: 120_000_000)
        media.perform(.toggle)
        report(media, playing: false, positionUS: 100_000_000, durationUS: 120_000_000)
        media.perform(.toggle)
        media.perform(.skip(seconds: NativeMediaSession.skipForwardSeconds))
        report(media, playing: true, positionUS: 10_000_000, durationUS: 120_000_000)
        media.perform(.skip(seconds: -NativeMediaSession.skipBackwardSeconds))
        media.perform(.seek(seconds: 42))
        media.perform(.pause)
        XCTAssertEqual(commands, [.pause, .play, .seek(seconds: 120), .seek(seconds: 0), .seek(seconds: 42), .pause])
        // A parked item: Play brings it back; nothing else applies to it.
        commands.removeAll()
        media.park(positionUS: 50_000_000, durationUS: 120_000_000)
        XCTAssertTrue(media.parked)
        media.perform(.toggle)
        media.perform(.skip(seconds: 30))
        media.perform(.pause)
        media.perform(.seek(seconds: 1))
        XCTAssertEqual(commands, [.play])
        let info = try XCTUnwrap(MPNowPlayingInfoCenter.default().nowPlayingInfo)
        XCTAssertEqual(info[MPMediaItemPropertyTitle] as? String, "Fixture")
        XCTAssertEqual(info[MPNowPlayingInfoPropertyElapsedPlaybackTime] as? Double, 50)
        XCTAssertEqual(info[MPNowPlayingInfoPropertyPlaybackRate] as? Double, 0)
        media.clearPresentation()
        XCTAssertNil(MPNowPlayingInfoCenter.default().nowPlayingInfo)
        media.perform(.play)
        XCTAssertEqual(commands, [.play])
    }

    func testAnObserverThatRevokesLeavesTheLockScreenEmpty() throws {
        var media: NativeMediaSession?
        var observed = 0
        let session = NativeMediaSession(player: AVPlayer(), audio: RecordingAudioSession(), command: { _ in },
                                         observation: { _ in
            observed += 1
            media?.revoke() // the owner ends the item while it consumes this observation
        })
        media = session
        try session.start(observeSystemEvents: false)
        defer { session.stop(); media = nil }
        authorize(session)
        report(session, playing: true)
        XCTAssertEqual(observed, 1)
        XCTAssertNil(MPNowPlayingInfoCenter.default().nowPlayingInfo, "the revoked item was put back on the lock screen")
        report(session, playing: true)
        XCTAssertEqual(observed, 1, "a revoked session still delivered observations")
    }

    private func authorize(_ media: NativeMediaSession) {
        media.authorize(title: "Fixture", validUntilContinuousUS: HostClock.sample().continuousUS + 60_000_000,
                        observationSource: .localDecoder)
    }
    /// Decoder facts, as the owner forwards them for the active engine.
    private func report(_ media: NativeMediaSession, playing: Bool,
                        positionUS: UInt64 = 100_000_000, durationUS: UInt64? = 120_000_000) {
        media.observeLocalDecoder(.init(positionUS: positionUS, durationUS: durationUS, playing: playing,
                                        rate: playing ? 1 : 0, observedAtContinuousUS: HostClock.sample().continuousUS))
    }
}

@MainActor
private final class RecordingAudioSession: NativeAudioSessionPort {
    var calls: [String] = []
    func activatePlayback() throws { calls.append("activate") }
    func deactivate() { calls.append("deactivate") }
}
#endif
