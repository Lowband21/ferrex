#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
import UIKit
import XCTest
@testable import FerrexFoundation

/// The production owner plays the hash-pinned media matrix end to end: the
/// real Rust lifecycle over the controlled account API (`HintConnection`), a
/// real authenticated origin per clip (tickets, cookie-scoped ranges), Rust's
/// engine rule, and real decoded frames from AVPlayer or the local decoder.
/// Simulator evidence only; physical playback is a separate gate.
@MainActor
final class OwnerEngineAcceptanceTests: XCTestCase {
    private struct Clip {
        let name: String
        let video: String
        let audio: String?
        let transfer: String?
        let engine: NativePlaybackEngine
    }

    /// The library's facts for each clip (decoder names, first audio stream),
    /// and the engine Rust's table names for it (`tests/playback_engine.rs`).
    private let matrix: [Clip] = [
        Clip(name: "video.mp4", video: "h264", audio: nil, transfer: nil, engine: .primary),
        Clip(name: "direct-aac.mp4", video: "h264", audio: "aac", transfer: nil, engine: .primary),
        Clip(name: "text-subtitles.mp4", video: "h264", audio: "aac", transfer: nil, engine: .primary),
        Clip(name: "surround-ac3.mp4", video: "h264", audio: "ac3", transfer: nil, engine: .primary),
        Clip(name: "surround-eac3.mp4", video: "h264", audio: "eac3", transfer: nil, engine: .primary),
        Clip(name: "surround-pcm.mov", video: "h264", audio: "pcm_s16le", transfer: nil, engine: .primary),
        Clip(name: "hdr10.mp4", video: "hevc", audio: nil, transfer: "smpte2084", engine: .primary),
        Clip(name: "hlg.mp4", video: "hevc", audio: nil, transfer: "arib-std-b67", engine: .primary),
        Clip(name: "remux-aac.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
        Clip(name: "convert-flac.mkv", video: "h264", audio: "flac", transfer: nil, engine: .local),
        Clip(name: "alternate-audio.mkv", video: "h264", audio: "flac", transfer: nil, engine: .local),
        Clip(name: "surround-dts.mkv", video: "h264", audio: "dca", transfer: nil, engine: .local),
        Clip(name: "surround-truehd.mkv", video: "h264", audio: "truehd", transfer: nil, engine: .local),
        Clip(name: "text-subtitles.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
        Clip(name: "styled-subtitles.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
    ]

    /// A short comparison using the same AAC packets, with no live account.
    /// Keep the output and level constant. The listener separately records
    /// heard, silent or uncertain for AVPlayer first, then VLCKit.
    func testMatchedAudioComparisonAcrossBothPlayers() async throws {
        let pair = try await MatchedAudioFixture.load()
        for (name, expected) in [("direct-aac.mp4", NativePlaybackEngine.primary), ("remux-aac.mkv", .local)] {
            let origin = try AuthenticatedPlaybackFixture(bytes: expected == .primary ? pair.mp4 : pair.mkv)
            defer { origin.stop() }
            let (owner, fixture) = try await signedInOwner(origin)
            defer { owner.stop() }
            let host = try window(containing: owner.localSurface)
            defer { host.isHidden = true }
            let layer = AVPlayerLayer()
            if expected == .primary {
                layer.player = owner.player
                layer.frame = host.bounds
                host.layer.addSublayer(layer)
            }
            defer { layer.removeFromSuperlayer(); layer.player = nil }

            let input = DiagnosticInput()
            let recorder = NativeDiagnostics(build: .init(version: nil, build: nil, osMajor: 17))
            let receive = recorder.playbackReceiver()
            PlaybackDiagnostics.install {
                receive($0)
                input.accept($0)
            }
            defer { PlaybackDiagnostics.install(nil) }
            let identity = try XCTUnwrap(owner.session.state.identity)
            try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: name,
                                         video: "h264", audio: "aac", transfer: nil, startMS: 0))
            guard owner.playback.engine == expected else { return XCTFail("The comparison needs two distinct players") }
            if expected == .primary {
                let item = try XCTUnwrap(owner.player.currentItem)
                try await eventually("display-ready AVPlayer layer", seconds: 15) { layer.isReadyForDisplay }
                owner.primaryDisplayReady(item)
            }
            try await frame(owner, name)
            // Allow an observation window. The clock bounds the interval only.
            try await eventually("eight-second listening interval", seconds: 25) {
                (owner.playback.observation?.positionUS ?? 0) >= 8_000_000
            }
            owner.pause()
            XCTAssertEqual(owner.playback.phase, .paused, "a stale playing tick must not keep the Pause control")
            XCTAssertEqual(owner.playback.engine, expected)
            XCTAssertEqual(fixture.tickets, 1)
            let requests = origin.snapshot()
            XCTAssertGreaterThan(requests.mediaRequests, 0)
            XCTAssertEqual(requests.leakedAccountHeaders, 0)
            XCTAssertEqual(requests.foreignCookies, 0)
            XCTAssertEqual(requests.cookiesOutsideMediaPath, 0)
            XCTAssertEqual(requests.cookiesToOtherHostName, 0)
            let events = input.events
            let measured = events.filter { $0.engine == expected && $0.outcome == .completed && $0.elapsedMS != nil }
            let phases = Set(measured.map(\.phase))
            XCTAssertTrue(phases.isSuperset(of: [.ticket, .audioActivation, .admission, .playerReady, .playing]))
            let sound = events.filter { $0.engine == expected }.compactMap(\.sound)
            XCTAssertTrue(sound.contains { $0.session == .activated && $0.selection == .selected })
            if expected == .local {
                XCTAssertTrue(phases.isSuperset(of: [.rangeHeaders, .firstMediaData, .firstRangeBody, .preflight,
                                                      .localPreroll, .displayedPicture]))
                XCTAssertTrue(sound.contains { $0.decoded == .advancing && $0.playedBuffers == .advancing })
            } else {
                XCTAssertTrue(phases.isSuperset(of: [.audioInspection, .displayReadyProxy]))
                XCTAssertFalse(phases.contains(.firstMediaData))
                XCTAssertTrue(sound.allSatisfy { $0.decoded == .unknown && $0.playedBuffers == .unknown })
            }
            // Verify that actual AVPlayer and VLCKit observations survive
            // the recorder's independent export allow-list, including sound.
            let snapshot = recorder.snapshot()
            let log = try XCTUnwrap(snapshot.files().first { $0.0 == "logs/playback-log.txt" })
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys]
            for event in events {
                let row = try encoder.encode(event)
                XCTAssertNotNil(log.1.range(of: row), "Missing \(event.phase) measurement in the export")
            }
            let exported = String(decoding: log.1, as: UTF8.self)
            let encoded = String(decoding: try encoder.encode(events), as: UTF8.self)
            for secret in [name, origin.mediaID.uuidString, "://", "Cookie", "Bearer", "alice", "127.0.0.1"] {
                guard !encoded.localizedCaseInsensitiveContains(secret),
                      !exported.localizedCaseInsensitiveContains(secret) else {
                    return XCTFail("An unapproved value crossed the probe")
                }
            }
            let times = measured.compactMap { event in
                event.elapsedMS.map { "\(event.phase.rawValue)=\($0)" }
            }.joined(separator: " ")
            print("matched-audio engine=\(expected.rawValue) elapsedMS \(times) listener=not_measured")
            let attachment = XCTAttachment(string: exported)
            attachment.name = "matched-\(expected.rawValue)-playback-log"
            attachment.lifetime = .keepAlways
            add(attachment)
        }
    }

    /// Consume a paced, multi-range MKV through the production ticket,
    /// decoder and clock. A one-second cached timestamp cannot pass by
    /// polling more often. Measure native clock events and pictures separately.
    func testPacedLocalStreamProducesFreshClockEventsAndHonorsPausedSpeedChanges() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.multiRangeMatroska(),
                                                      pacedPieceBytes: 384 * 1024, strongValidator: true)
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let name = "paced.mkv"
        var input = request(file: origin.mediaID, authority: identity.authority, extension: name,
                            video: "h264", audio: "aac", transfer: nil, startMS: 1_500)
        input.startPaused = true
        try await owner.play(input)
        XCTAssertEqual(owner.playback.engine, .local)
        // A room join must get its first clock before issuing Play.
        try await eventually("paused party preroll has a clock") { owner.localSynchronizationObservation?.playing == false }
        XCTAssertNil(owner.pausedStory(file: input.file))
        XCTAssertNil(owner.holdForStory(file: input.file))
        XCTAssertEqual(owner.playback.phase, .paused)
        owner.resume()
        try await frame(owner, name)
        try await eventually("local clock reaches steady playback") {
            (owner.localSynchronizationObservation?.positionUS ?? 0) >= 2_500_000
        }
        let tracks = try await owner.playbackTracks()
        let audio = try XCTUnwrap(tracks.audio.first)
        try await owner.selectTrack(.audio(audio.id), generation: tracks.generation)
        owner.pause()
        try await eventually("paused decoder") { owner.localSynchronizationObservation?.playing == false }
        let paused = try XCTUnwrap(owner.localSynchronizationObservation)
        owner.setPlaybackRate(1.25)
        try await Task.sleep(for: .milliseconds(250))
        XCTAssertEqual(owner.playback.phase, .paused)
        let held = try XCTUnwrap(owner.localSynchronizationObservation)
        XCTAssertFalse(held.playing)
        XCTAssertEqual(Double(held.positionUS), Double(paused.positionUS), accuracy: 50_000)
        owner.resume()
        try await eventually("resumed decoder") {
            guard let sample = owner.localSynchronizationObservation else { return false }
            return sample.playing && sample.positionUS > paused.positionUS + 500_000
        }
        let first = try XCTUnwrap(owner.localSynchronizationObservation)
        let pictures = try XCTUnwrap(owner.localLatest).displayedPictures
        var last = first
        var samples = 0
        var longest: UInt64 = 0
        var lastPulse = ContinuousClock.now
        var mainGap = Duration.zero
        let until = ContinuousClock.now.advanced(by: .seconds(2))
        while ContinuousClock.now < until {
            try await Task.sleep(for: .milliseconds(15))
            let pulse = ContinuousClock.now
            mainGap = max(mainGap, lastPulse.duration(to: pulse))
            lastPulse = pulse
            guard let sample = owner.localSynchronizationObservation, sample.playing,
                  sample.observedAtContinuousUS > last.observedAtContinuousUS,
                  sample.positionUS > last.positionUS else { continue }
            longest = max(longest, sample.observedAtContinuousUS - last.observedAtContinuousUS)
            samples += 1
            last = sample
        }
        longest = max(longest, HostClock.sample().continuousUS - last.observedAtContinuousUS)
        let elapsed = max(1, last.observedAtContinuousUS - first.observedAtContinuousUS)
        let pace = Double(last.positionUS - first.positionUS) / Double(elapsed)
        let displayed = try XCTUnwrap(owner.localLatest).displayedPictures
        let requests = origin.snapshot()
        print("paced-local samples=\(samples) maxGapUS=\(longest) mainGap=\(mainGap) pace=\(pace) pictures=\(pictures)..\(displayed) ranges=\(requests.rangeRequests)")
        XCTAssertGreaterThan(samples, 12)
        // A gap this long puts the engine back in buffering. A burst
        // of updates afterwards must not mask a blocked main actor.
        XCTAssertLessThan(mainGap, .milliseconds(500))
        XCTAssertLessThan(longest, 500_000)
        XCTAssertEqual(pace, 1.25, accuracy: 0.18)
        XCTAssertGreaterThan(displayed, pictures)
        XCTAssertGreaterThan(requests.rangeRequests, 1)
        XCTAssertEqual(requests.leakedAccountHeaders, 0)
        XCTAssertEqual(requests.foreignCookies, 0)
        XCTAssertEqual(fixture.tickets, 1)
        owner.stopPlayback()
        XCTAssertNil(owner.localSynchronizationObservation)
        do {
            try await owner.selectTrack(.subtitle(nil), generation: tracks.generation)
            XCTFail("a closed player has no tracks")
        } catch LocalMediaError.revoked {}
        XCTAssertEqual(owner.playback.rate, 1)
    }

    func testPrimaryPlayerTrimsAndRestoresWithoutRestartingAPauseOrChangingMute() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.syntheticMovie())
        defer { origin.stop() }
        let (owner, _) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "video.mp4",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        try await eventually("primary clock playing", seconds: 15) { owner.playback.phase == .playing }
        XCTAssertEqual(owner.playback.engine, .primary)
        owner.player.volume = 0.45
        owner.player.isMuted = true
        owner.setSynchronizationGain(0)
        XCTAssertEqual(owner.player.volume, 0)
        owner.setSynchronizationGain(1)
        XCTAssertEqual(owner.player.volume, 0.45, accuracy: 0.001)
        XCTAssertTrue(owner.player.isMuted)
        owner.pause()
        owner.setPlaybackRate(1.25)
        XCTAssertEqual(owner.player.rate, 0)
        owner.resume()
        try await eventually("requested speed after resume") { abs(owner.player.rate - 1.25) < 0.001 }
        owner.setPlaybackRate(0.98)
        try await eventually("primary speed trim") { abs(owner.player.rate - 0.98) < 0.001 }
        owner.stopPlayback()
        XCTAssertEqual(owner.player.defaultRate, 1)
        XCTAssertEqual(owner.player.rate, 0)
    }

    /// An actual silent AAC stream still has a selected track, decoded
    /// packets and played buffers. None is evidence that the listener heard it.
    func testSilentAACCanAdvanceBothLocalAudioCounters() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.silentMatroska())
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let input = DiagnosticInput()
        PlaybackDiagnostics.install { input.accept($0) }
        defer { PlaybackDiagnostics.install(nil) }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "silent.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        XCTAssertEqual(owner.playback.engine, .local)
        try await frame(owner, "silent.mkv")
        try await eventually("silent track decoded and played", seconds: 15) {
            let sound = owner.playback.sound
            return (owner.playback.observation?.positionUS ?? 0) >= 4_000_000
                && sound?.session == .activated && sound?.selection == .selected
                && sound?.decoded == .advancing && sound?.playedBuffers == .advancing
        }
        XCTAssertTrue(input.events.contains {
            $0.engine == .local && $0.sound?.selection == .selected &&
                $0.sound?.decoded == .advancing && $0.sound?.playedBuffers == .advancing
        })
        XCTAssertEqual(fixture.tickets, 1)
    }

    func testLocalActivationRefusalLeavesPausedPrerollForExplicitPlay() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.load().mkv)
        defer { origin.stop() }
        let audio = RefusingPlaybackAudio()
        let (owner, fixture) = try await signedInOwner(origin, audio: audio)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let log = NativeDiagnostics(build: .init(version: nil, build: nil, osMajor: 17))
        PlaybackDiagnostics.install(log.playbackReceiver())
        defer { PlaybackDiagnostics.install(nil) }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "remux-aac.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 2_000))
        XCTAssertEqual(owner.playback.engine, .local)
        XCTAssertEqual(owner.playback.phase, .paused)
        XCTAssertEqual(owner.playback.sound?.session, .activationFailed)
        XCTAssertNotNil(owner.playback.readiness.readyMS)
        XCTAssertNil(owner.playback.readiness.playingMS)
        XCTAssertFalse(owner.localLatest?.playing == true)
        // Show the audio refusal without converting the preroll seek into
        // a viewing or a progress event, including queued offline work.
        owner.pause()
        await owner.progressWritten()
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
        let scope = try WriteScope(identity)
        XCTAssertTrue(try owner.writes.store.pending(OrdinaryViewing.name, in: scope).isEmpty)
        let paused = log.snapshot()
        XCTAssertGreaterThan(paused.counts.playbackErrors, 0)
        let failure = try XCTUnwrap(paused.files().first { $0.0 == "logs/playback-log.txt" })
        XCTAssertNotNil(failure.1.range(of: Data("\"session\":\"activationFailed\"".utf8)))

        audio.refused = false
        owner.resume()
        try await eventually("local player resumes the retained grant") {
            owner.playback.phase == .playing && owner.playback.sound?.session == .activated
        }
        try await frame(owner, "remux-aac.mkv")
        XCTAssertNotNil(owner.playback.readiness.playingMS)
        XCTAssertNotNil(owner.playback.readiness.displayMS)
        XCTAssertEqual(fixture.tickets, 1)
        let resumed = try XCTUnwrap(log.snapshot().files().first { $0.0 == "logs/playback-log.txt" })
        XCTAssertNotNil(resumed.1.range(of: Data("\"session\":\"activated\"".utf8)))
        owner.stopPlayback()
        XCTAssertNil(owner.playback.sound)
        XCTAssertNil(owner.playback.readiness.displayMS)
    }

    func testEveryMatrixClipPlaysThroughTheOwnerOnTheEngineRustPicks() async throws {
        let root = try corpus()
        for clip in matrix {
            let origin = try AuthenticatedPlaybackFixture(bytes: Data(contentsOf: root.appendingPathComponent(clip.name)))
            defer { origin.stop() }
            let (owner, fixture) = try await signedInOwner(origin)
            defer { owner.stop() }
            let host = try window(containing: owner.localSurface)
            defer { host.isHidden = true }
            let identity = try XCTUnwrap(owner.session.state.identity)
            let begin = ContinuousClock.now
            try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: clip.name,
                                         video: clip.video, audio: clip.audio, transfer: clip.transfer, startMS: 0))
            XCTAssertEqual(owner.playback.engine, clip.engine, "\(clip.name): Rust's engine")
            try await frame(owner, clip.name)
            let startup = begin.duration(to: .now)
            XCTAssertEqual(owner.playback.engine, clip.engine, "\(clip.name): a fallback replaced the engine")
            let first = owner.playback.observation?.positionUS ?? 0
            try await eventually("\(clip.name): the observed position advances", seconds: 10) {
                (owner.playback.observation?.positionUS ?? 0) > first + 1_000_000
            }
            if clip.engine == .local {
                XCTAssertNotNil(owner.playback.readiness.displayMS)
            } else {
                // This test renders through AVPlayerItemVideoOutput. No
                // player layer has yet supplied a display-ready signal.
                XCTAssertNil(owner.playback.readiness.displayMS)
            }
            XCTAssertNotNil(owner.playback.readiness.readyMS)
            XCTAssertNotNil(owner.playback.readiness.playingMS)
            if clip.name == "video.mp4" {
                try await eventually("video-only control reports absent audio") {
                    owner.playback.sound?.tracks == .absent
                }
            } else if clip.name == "direct-aac.mp4" || clip.name == "remux-aac.mkv" {
                try await eventually("matched AAC selects an actual track") {
                    owner.playback.sound?.session == .activated && owner.playback.sound?.selection == .selected
                }
                if clip.engine == .local {
                    try await eventually("decoded audio and played buffers advance past preroll") {
                        owner.playback.sound?.decoded == .advancing && owner.playback.sound?.playedBuffers == .advancing
                    }
                } else {
                    XCTAssertEqual(owner.playback.sound?.decoded, .unknown)
                    XCTAssertEqual(owner.playback.sound?.playedBuffers, .unknown)
                    let item = try XCTUnwrap(owner.player.currentItem)
                    let layer = AVPlayerLayer(player: owner.player)
                    layer.frame = host.bounds
                    host.layer.addSublayer(layer)
                    defer { layer.removeFromSuperlayer(); layer.player = nil }
                    try await eventually("the AVPlayer layer has a displayable frame") { layer.isReadyForDisplay }
                    owner.primaryDisplayReady(item)
                    XCTAssertNotNil(owner.playback.readiness.displayMS)
                }
            }
            owner.pause()
            try await eventually("\(clip.name): paused") { owner.playback.phase == .paused }
            owner.resume()
            try await eventually("\(clip.name): playing again", seconds: 10) { owner.playback.phase == .playing }
            owner.seek(seconds: 14)
            try await eventually("\(clip.name): the seek is observed", seconds: 10) {
                (owner.playback.observation?.positionUS ?? 0) >= 13_500_000
            }
            try await eventually("\(clip.name): the clip plays to its end", seconds: 25) { owner.playback.phase == .ended }
            XCTAssertNil(owner.playbackStop, "\(clip.name): the end of the file is not a failure")
            XCTAssertEqual(owner.session.state.identity, identity, "\(clip.name): the session changed")
            XCTAssertTrue(owner.localSurface.subviews.isEmpty, "\(clip.name): the decoder surface outlived the item")
            XCTAssertNil(owner.player.currentItem)
            XCTAssertNil(owner.playback.readiness.readyMS)
            XCTAssertNil(owner.playback.readiness.displayMS)
            XCTAssertNil(owner.playback.sound)
            let evidence = origin.snapshot()
            XCTAssertEqual(fixture.tickets, 1, "\(clip.name): one ticket, no fallback")
            XCTAssertGreaterThan(evidence.mediaRequests, 0)
            XCTAssertEqual(evidence.leakedAccountHeaders, 0)
            XCTAssertEqual(evidence.cookiesOutsideMediaPath, 0)
            XCTAssertEqual(evidence.cookiesToOtherHostName, 0)
            XCTAssertEqual(evidence.foreignCookies, 0)
            let report = "owner-engine fixture=\(clip.name) engine=\(clip.engine) startup=\(startup) tickets=\(fixture.tickets) mediaRequests=\(evidence.mediaRequests) ranges=\(evidence.rangeRequests) fallback=false"
            print(report)
            let attachment = XCTAttachment(string: report)
            attachment.name = clip.name + "-owner-engine"
            attachment.lifetime = .keepAlways
            add(attachment)
        }
    }

    func testMatroskaReportedAsMP4FallsBackToTheLocalEngineWithoutRevokingAnything() async throws {
        let bytes = try await MatchedAudioFixture.load().mkv
        for start: UInt64 in [0, 5_000] {
            let origin = try AuthenticatedPlaybackFixture(bytes: bytes)
            defer { origin.stop() }
            let (owner, fixture) = try await signedInOwner(origin)
            defer { owner.stop() }
            let host = try window(containing: owner.localSurface)
            defer { host.isHidden = true }
            let identity = try XCTUnwrap(owner.session.state.identity)
            let lease = try XCTUnwrap(owner.lifetime)
            // Misleading library facts: Rust routes it to AVPlayer, which
            // refuses the Matroska bytes before any frame.
            try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "movie.mp4",
                                         video: "h264", audio: "aac", transfer: nil, startMS: start))
            try await eventually("start \(start): fell back to the local engine", seconds: 25) {
                owner.playback.engine == .local && owner.playback.phase == .playing
            }
            try await frame(owner, "remux-aac.mkv as mp4, start \(start)")
            XCTAssertNil(owner.playbackStop)
            XCTAssertEqual(fixture.tickets, 2, "one ticket per engine")
            XCTAssertEqual(owner.session.state.identity, identity, "a fallback changed the session")
            XCTAssertTrue(owner.lifetime === lease, "a fallback withdrew native permits")
            XCTAssertNotNil(fixture.profile)
            XCTAssertGreaterThanOrEqual(owner.playback.observation?.positionUS ?? 0, start * 1000 > 1_000_000 ? start * 1000 - 1_000_000 : 0,
                                        "the fallback did not keep the start")
            print("owner-engine fallback start=\(start) tickets=\(fixture.tickets)")
        }
    }

    func testSignOutDuringLocalPlaybackClearsTheSurfaceBeforeTheSessionEnds() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.load().mkv)
        defer { origin.stop() }
        let (owner, _) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "remux-aac.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        try await frame(owner, "remux-aac.mkv")
        var clearedWhenSessionEnded: Bool?
        owner.onChange = { [unowned owner] in
            if clearedWhenSessionEnded == nil, owner.session.state.identity == nil {
                clearedWhenSessionEnded = owner.localSurface.subviews.isEmpty && owner.playback.engine == nil
            }
        }
        try await owner.logout()
        XCTAssertEqual(clearedWhenSessionEnded, true, "the session ended while the decoder surface still showed frames")
        XCTAssertTrue(owner.localSurface.subviews.isEmpty)
        XCTAssertEqual(owner.playback.phase, .idle)
        let reads = origin.snapshot().mediaRequests
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(origin.snapshot().mediaRequests, reads, "the decoder kept reading after sign-out")
    }

    func testLocalPlaybackKeepsDecodingAcrossAnInPlaceRenewalAskedForAgain() async throws {
        // A 12 s window: the transport renews about 6 s in, and the server
        // renews the live grant in place. The first renewal goes unanswered
        // (a network handover); it is asked for again before the cutoff.
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.load().mkv,
                                                      renewsInPlace: true, ticketLifetime: 12)
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "remux-aac.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        try await frame(owner, "remux-aac.mkv")
        let ticket = "api/v1/stream/\(origin.mediaID.uuidString.lowercased())/ticket"
        fixture.unanswered[ticket] = 1
        try await eventually("renewed and still decoding past the first window", seconds: 25) {
            fixture.tickets >= 2 && (owner.playback.observation?.positionUS ?? 0) > 13_000_000
        }
        XCTAssertEqual(fixture.unanswered[ticket], 0, "the first renewal was answered")
        XCTAssertNil(owner.playbackStop)
        XCTAssertEqual(owner.playback.engine, .local)
        XCTAssertEqual(origin.snapshot().distinctGrants, 1, "an in-place renewal is the same grant")
        // The unanswered ticket reported reachability, so the lifecycle may
        // have verified access again (a new snapshot) in the same session.
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
    }

    func testAnAccessReverificationDuringLocalPlaybackKeepsTheDecodersClock() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.load().mkv)
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let authority = try XCTUnwrap(owner.session.state.identity?.authority)
        try await owner.play(request(file: origin.mediaID, authority: authority, extension: "remux-aac.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        try await frame(owner, "remux-aac.mkv")
        let lease = try XCTUnwrap(owner.lifetime)
        let verifications = fixture.api.count("api/v1/users/me/content-access")
        // Access is verified again and the lease extended in place: the media
        // session must keep following the local decoder, not AVPlayer's idle clock.
        owner.driver?.send(.accessStale(epoch: authority.epoch))
        try await eventually("verified again", seconds: 10) {
            fixture.api.count("api/v1/users/me/content-access") > verifications
        }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(owner.lifetime === lease, "the verification replaced the lease")
        let before = owner.playback.observation?.positionUS ?? 0
        XCTAssertGreaterThan(before, 0)
        try await eventually("the decoder's clock still advances after the verification", seconds: 10) {
            (owner.playback.observation?.positionUS ?? 0) > before + 1_000_000
        }
        XCTAssertEqual(owner.playback.engine, .local)
        XCTAssertNil(owner.playbackStop)
    }

    func testALocalResumeOpensAtItsStart() async throws {
        // 120 s, so a start of 45 s is a real resume; reported as Matroska so
        // Rust routes it to the local engine, which sniffs the MP4 bytes.
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, _) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "movie.mkv",
                                     video: "h264", audio: nil, transfer: nil, startMS: 45_000))
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually("observed at the start", seconds: 10) {
            (owner.playback.observation?.positionUS ?? 0) >= 44_000_000
        }
        try await frame(owner, "movie.mkv at 45 s")
        XCTAssertLessThan(owner.playback.observation?.positionUS ?? .max, 60_000_000)
        // The decoder's clock is the file's own: not relative to the start.
        XCTAssertEqual(Double(owner.playback.observation?.durationUS ?? 0) / 1_000_000, 120, accuracy: 0.5)
        XCTAssertNil(owner.playbackStop)
    }

    // MARK: - Helpers

    private func corpus() throws -> URL {
        #if SWIFT_PACKAGE
        let bundle = Bundle.module
        #else
        let bundle = Bundle(for: Self.self)
        #endif
        guard let root = bundle.url(forResource: "GeneratedCorpus", withExtension: nil) else {
            throw XCTSkip("Mandatory media matrix not staged: run apple-test with --media-fixtures and --media-fixtures-sha256; this skip is NOT media acceptance")
        }
        return root.appendingPathComponent("matrix")
    }

    private func signedInOwner(_ origin: AuthenticatedPlaybackFixture, audio: any NativeAudioSessionPort = SystemAudioSession())
        async throws -> (NativeAuthorityOwner, HintConnection) {
        let fixture = HintConnection()
        fixture.playback = (origin, try await origin.start())
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, audioSession: audio)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually("signed in") { owner.session.state.identity != nil && owner.canBrowse }
        return (owner, fixture)
    }

    private func request(file: UUID, authority: Authority, extension name: String, video: String, audio: String?,
                         transfer: String?, startMS: UInt64) -> NativePlaybackRequest {
        NativePlaybackRequest(authority: authority, file: file, logical: UUID(), kind: .movie, title: name,
                              startMS: startMS, facts: EngineFacts(fileExtension: (name as NSString).pathExtension,
                                                                   videoCodec: video, audioCodec: audio, colorTransfer: transfer,
                                                                   localEngine: true, primaryRefused: false))
    }

    /// A real decoded frame on the engine that plays: an AVPlayer pixel
    /// buffer, or the local decoder's decoded and displayed pictures with its
    /// CoreMedia sample-buffer layer rendering.
    private func frame(_ owner: NativeAuthorityOwner, _ name: String) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        if owner.playback.engine == .local {
            while ContinuousClock.now < deadline {
                if let latest = owner.localLatest, latest.decodedVideo > 0, latest.displayedPictures > 0,
                   sampleLayers(owner.localSurface.layer).contains(where: { $0.status == .rendering }) { return }
                try await Task.sleep(for: .milliseconds(50))
            }
            XCTFail("\(name): no decoded and displayed local frame")
            throw LocalMediaError.timedOut
        }
        let item = try XCTUnwrap(owner.player.currentItem, "\(name): no AVPlayer item")
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        item.add(output)
        defer { item.remove(output) }
        while ContinuousClock.now < deadline {
            guard owner.player.currentItem === item, item.status != .failed else { break }
            let time = owner.player.currentTime()
            if time.isNumeric, output.hasNewPixelBuffer(forItemTime: time),
               output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) != nil { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        // Never print the item's error or access log: they carry the media URL.
        XCTFail("\(name): no decoded AVPlayer frame")
        throw PlaybackTransportError.streamFailed
    }

    private func sampleLayers(_ layer: CALayer) -> [AVSampleBufferDisplayLayer] {
        (layer as? AVSampleBufferDisplayLayer).map { [$0] } ?? (layer.sublayers ?? []).flatMap(sampleLayers)
    }

    private func window(containing view: UIView) throws -> UIWindow {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let controller = UIViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        view.frame = controller.view.bounds
        view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        controller.view.addSubview(view)
        return window
    }

    private func eventually(_ description: String, seconds: Double = 5, _ predicate: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .milliseconds(Int(seconds * 1000)))
        while ContinuousClock.now < deadline {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(predicate(), description)
        guard predicate() else { throw NativeRequestError.stale }
    }
}
#endif
