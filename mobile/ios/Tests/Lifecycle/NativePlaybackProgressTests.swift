#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
import UIKit
import XCTest
@testable import FerrexFoundation

/// The real player and both engines over the controlled session and
/// authenticated media origin. No alternate legacy progress path exists.
@MainActor
final class NativePlaybackProgressTests: XCTestCase {
    func testStoryKeepsTheExactFilmWithoutAnExtraViewingAndRestoresOnlyItsOwnPause() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 60_000_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        let request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                     startMS: 40_000, extension: "mp4")
        var intervals = [UInt64]()
        var invalidated = 0
        owner.onStoryObservation = { file, observation in
            XCTAssertEqual(file, request.file)
            if let observation { intervals.append(observation.positionUS) }
        }
        owner.onStoryInvalidated = { invalidated += 1 }
        try await owner.play(request)
        try await eventually(seconds: 12) { intervals.count >= 2 }
        await owner.progressWritten()
        let writes = fixture.progressWrites.count
        let begins = fixture.begins.count
        let item = try XCTUnwrap(owner.player.currentItem)
        XCTAssertNil(owner.pausedStory(file: request.file))
        XCTAssertNil(owner.holdForStory(file: UUID()))
        let hold = try XCTUnwrap(owner.holdForStory(file: request.file))
        XCTAssertGreaterThanOrEqual(hold.positionMS, 39_500)
        let position = owner.player.currentTime().seconds
        let samples = intervals.count
        XCTAssertEqual(owner.playback.phase, .paused)
        XCTAssertNil(owner.holdForStory(file: request.file))
        try await Task.sleep(for: .milliseconds(400))
        await owner.progressWritten()
        XCTAssertTrue(owner.ownsStoryHold(hold.token))
        XCTAssertTrue(item === owner.player.currentItem)
        XCTAssertEqual(owner.player.currentTime().seconds, position, accuracy: 0.05)
        XCTAssertEqual(intervals.count, samples)
        XCTAssertEqual(fixture.progressWrites.count, writes)
        XCTAssertEqual(fixture.begins.count, begins)
        owner.endStoryHold(hold.token, resume: true)
        try await eventually { intervals.count > samples }
        XCTAssertTrue(item === owner.player.currentItem)
        owner.pause()
        XCTAssertNil(owner.pausedStory(file: UUID()))
        let ambient = try XCTUnwrap(owner.pausedStory(file: request.file))
        let paused = try XCTUnwrap(owner.holdForStory(file: request.file))
        XCTAssertEqual(ambient.positionMS, paused.positionMS)
        XCTAssertNil(owner.pausedStory(file: request.file))
        owner.endStoryHold(paused.token, resume: true)
        XCTAssertEqual(owner.playback.phase, .paused)
        let superseded = try XCTUnwrap(owner.holdForStory(file: request.file))
        owner.pause()
        XCTAssertFalse(owner.ownsStoryHold(superseded.token))
        XCTAssertNil(owner.storyLanguages(superseded.token).audio)
        XCTAssertNil(owner.storyLanguages(superseded.token).captions)
        owner.endStoryHold(superseded.token, resume: true)
        XCTAssertEqual(owner.playback.phase, .paused)
        XCTAssertEqual(invalidated, 1)
        let original = try XCTUnwrap(owner.holdForStory(file: request.file))
        try await signIn(owner, as: "bob")
        XCTAssertFalse(owner.ownsStoryHold(original.token))
        owner.endStoryHold(original.token, resume: true)
        XCTAssertNil(owner.player.currentItem)
        XCTAssertEqual(owner.playback.phase, .idle)
    }

    func testExplicitPausedStoryStartUsesTheRealClockWithoutRecordingAViewing() async throws {
        try await checkStoryStart("mp4")
        try await checkStoryStart("mkv")
    }

    private func checkStoryStart(_ name: String) async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        var host: UIWindow?
        if name == "mkv" { host = try window(containing: owner.localSurface) }
        defer { host?.isHidden = true }
        var request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                     startMS: 40_000, extension: name)
        request.startPaused = true
        request.storyStart = true
        var samples = 0
        owner.onStoryObservation = { _, value in if value != nil { samples += 1 } }
        try await owner.play(request)
        XCTAssertEqual(owner.playback.engine, name == "mkv" ? .local : .primary)
        try await eventually(seconds: 10) { owner.pausedStory(file: request.file) != nil }
        let point = try XCTUnwrap(owner.pausedStory(file: request.file))
        XCTAssertEqual(Double(point.positionMS), 40_000, accuracy: 1_000)
        let hold = try XCTUnwrap(owner.holdForStory(file: request.file))
        XCTAssertEqual(hold.positionMS, point.positionMS)
        owner.endStoryHold(hold.token, resume: true)
        XCTAssertEqual(owner.playback.phase, .paused)
        owner.stopPlayback()
        await owner.progressWritten()
        XCTAssertEqual(samples, 0)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
        XCTAssertTrue(fixture.begins.isEmpty)
    }

    func testThePlayerWritesWhilePlayingOnPauseAndOnCloseWithTheRequestsIdentity() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        let request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority, startMS: 40_000,
                                     extension: "mp4")
        try await owner.play(request)
        try await eventually(seconds: 10) { fixture.progressWrites.count >= 2 }
        for write in fixture.progressWrites {
            XCTAssertEqual(write.binding.media_id, NativeWatchMedia(logical: request.logical, kind: .movie))
            XCTAssertEqual(write.binding.device_id, identity.deviceID.uuidString.lowercased())
            XCTAssertEqual(write.terminal, .heartbeat)
            XCTAssertGreaterThanOrEqual(write.position, 39.5)
            XCTAssertLessThan(write.position, 120)
            XCTAssertEqual(write.duration, 120, accuracy: 0.5)
        }
        XCTAssertEqual(fixture.begins.count, 1)
        XCTAssertEqual(fixture.begins.first?.intent, "resume")
        let positions = fixture.progressWrites.map(\.position)
        XCTAssertEqual(positions, positions.sorted(), "progress went backwards")
        let beforePause = fixture.progressWrites.count
        owner.pause() // writes at once
        await owner.progressWritten()
        XCTAssertGreaterThan(fixture.progressWrites.count, beforePause, "pausing wrote nothing")
        let paused = try XCTUnwrap(fixture.progressWrites.last)
        let afterPause = fixture.progressWrites.count
        try await Task.sleep(for: .milliseconds(2_500))
        XCTAssertEqual(fixture.progressWrites.count, afterPause, "a paused item kept writing")
        owner.stopPlayback() // closing writes too
        await owner.progressWritten()
        XCTAssertEqual(fixture.progressWrites.count, afterPause + 1, "closing wrote nothing")
        XCTAssertEqual(fixture.progressWrites.last?.terminal, .stop)
        XCTAssertEqual(fixture.progressWrites.map(\.event_sequence), (1...fixture.progressWrites.count).map { Int64($0) })
        XCTAssertEqual(try XCTUnwrap(fixture.progressWrites.last).position, paused.position, accuracy: 0.3)
        XCTAssertEqual(owner.session.state.identity, identity)
    }

    func testTheEndOfTheFileWritesItsWholeDuration() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 13_000, extension: "mp4"))
        try await eventually(seconds: 20) { owner.playback.phase == .ended }
        await owner.progressWritten()
        let last = try XCTUnwrap(fixture.progressWrites.last)
        XCTAssertEqual(last.terminal, .eof)
        XCTAssertEqual(last.position, last.duration, "the end of the file is its whole duration")
        XCTAssertEqual(last.duration, 16, accuracy: 0.5)
    }

    func testNothingIsWrittenAtZero() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        let request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority, startMS: 0, extension: "mp4")
        // Closed before anything played: its position is zero, which would
        // delete the account's progress row.
        try await owner.play(request)
        owner.stopPlayback()
        await owner.progressWritten()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(fixture.begins.isEmpty, "an unplayed file opened a viewing")
        XCTAssertTrue(fixture.progressWrites.isEmpty, "a zero position was written")
        try await owner.play(request)
        try await eventually(seconds: 10) { fixture.progressWrites.count >= 2 }
        XCTAssertTrue(fixture.progressWrites.allSatisfy { $0.position > 0 })
    }

    func testNoSampleIsSentUnderAnotherSession() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        fixture.holdProgress = true
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 30_000, extension: "mp4"))
        try await eventually(seconds: 10) { fixture.progressWrites.count == 1 } // held in flight
        owner.pause() // a later sample waits behind it
        try await signIn(owner, as: "bob")
        fixture.releaseProgress()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(fixture.progressWrites.count, 1, "alice's waiting sample was sent after bob signed in")
        XCTAssertEqual(owner.playback.phase, .idle)
    }

    func testInterruptedObservationAndCloseResumeInOrderOnlyAfterVerifiedRelaunch() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop(); fixture.releaseProgress() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let scope = try WriteScope(identity)
        let journal = owner.writes.store
        fixture.holdProgress = true
        owner.progressCadenceUS = 1_000_000
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 30_000, extension: "mp4"))
        try await eventually(seconds: 10) { fixture.progressWrites.count == 1 }
        let sent = try XCTUnwrap(fixture.progressWrites.first)
        owner.pause()
        owner.stopPlayback()
        owner.stop()
        fixture.releaseProgress()
        let rows = try journal.pending(OrdinaryViewing.name, in: scope)
        XCTAssertGreaterThanOrEqual(rows.count, 3)
        XCTAssertEqual(rows.first?.operation.id.journalID, sent.command_id)

        let restored = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, journalDirectory: journal.directory)
        defer { restored.stop() }
        try restored.start()
        XCTAssertNil(restored.session.state.identity)
        XCTAssertEqual(fixture.progressWrites, [sent])
        try await restored.reconnect()
        try await eventually { restored.session.state.identity != nil && restored.canBrowse }
        await restored.progressWritten()
        XCTAssertEqual(fixture.begins.count, 1)
        XCTAssertEqual(fixture.progressWrites.dropFirst().first, sent)
        XCTAssertEqual(fixture.progressWrites.dropFirst().map(\.command_id), rows.map { $0.operation.id.journalID })
        XCTAssertEqual(fixture.progressWrites.last?.terminal, .stop)
        XCTAssertTrue(try journal.pending(OrdinaryViewing.name, in: scope).isEmpty)
        XCTAssertGreaterThan(restored.session.watchRevision, 0)
    }

    func testARefusedWriteKeepsPlayingWhileTheLifecycleVerifiesAccess() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        fixture.progressStatus = 403
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 30_000, extension: "mp4"))
        let verifications = fixture.api.count("api/v1/users/me/content-access")
        try await eventually(seconds: 10) {
            !fixture.progressWrites.isEmpty && fixture.api.count("api/v1/users/me/content-access") > verifications
        }
        try await eventually(seconds: 5) { owner.session.state.identity != nil }
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
        XCTAssertNotNil(owner.player.currentItem, "a refused progress write stopped playback")
        XCTAssertNil(owner.playbackStop)
        try await eventually { owner.playback.phase == .playing }
        XCTAssertLessThan(fixture.progressWrites.count, 8, "a refusal caused a tight re-verification loop")
    }

    func testLocalPlaybackWritesFromItsDecoderAndNeverBeforeItsStart() async throws {
        // 120 s, reported as Matroska: Rust routes it to the local decoder.
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        owner.progressCadenceUS = 1_000_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 45_000, extension: "mkv"))
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually(seconds: 15) { fixture.progressWrites.count >= 2 }
        owner.stopPlayback()
        await owner.progressWritten()
        for write in fixture.progressWrites {
            XCTAssertGreaterThanOrEqual(write.position, 44, "a position from before the resume seek overwrote the resume point")
            XCTAssertEqual(write.duration, 120, accuracy: 0.5)
        }
    }

    /// Use the same AAC Matroska control as the decoder duration test.
    /// An empty successful response still lacks the receipt for this EOF.
    func testLocalReplayRecoversAMissingEOFReceiptAfterCloseWithoutStartingAnotherViewing() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.load().mkv)
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let scope = try WriteScope(identity)
        var request = productRequest(file: origin.mediaID, kind: .episode, authority: identity.authority,
                                     startMS: 0, extension: "mkv")
        request.intent = .replayFromBeginning
        var attempts = [Data]()
        fixture.journalAnswer = { path, method, body in
            guard method == "POST", path.hasSuffix("/observations") else { return nil }
            let bytes = try XCTUnwrap(body)
            let observation = try JSONDecoder().decode(ViewingObservation.self, from: bytes)
            guard observation.terminal == .eof else { return nil }
            attempts.append(bytes)
            return attempts.count == 1 ? NativeResponse(status: 200) : nil
        }

        try await owner.play(request)
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually(seconds: 35) { owner.playback.phase == .ended && !attempts.isEmpty }
        owner.stopPlayback()
        try await eventually(seconds: 10) { fixture.progressWrites.last?.terminal == .eof }
        await owner.progressWritten()

        XCTAssertEqual(fixture.begins.map(\.intent), ["replay_from_beginning"])
        XCTAssertEqual(attempts.count, 2)
        XCTAssertEqual(attempts.first, attempts.last)
        XCTAssertEqual(fixture.progressWrites.filter { $0.terminal != .heartbeat }.map(\.terminal), [.eof])
        let final = try XCTUnwrap(fixture.progressWrites.last)
        XCTAssertEqual(final.binding.media_id, NativeWatchMedia(logical: request.logical, kind: .episode))
        XCTAssertEqual(final.position, final.duration)
        XCTAssertEqual(final.duration, 18, accuracy: 0.5)
        XCTAssertTrue(try owner.writes.store.pending(OrdinaryViewing.name, in: scope).isEmpty)
    }

    func testLocalEndOfFileWritesItsWholeDuration() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await MatchedAudioFixture.load().mkv)
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .episode, authority: identity.authority,
                                            startMS: 14_000, extension: "mkv"))
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually(seconds: 25) { owner.playback.phase == .ended }
        await owner.progressWritten()
        let last = try XCTUnwrap(fixture.progressWrites.last)
        XCTAssertEqual(last.terminal, .eof)
        XCTAssertEqual(last.binding.media_id.kind, .episode)
        XCTAssertEqual(last.position, last.duration, "the decoder's last clock replaced the duration")
        XCTAssertEqual(last.duration, 18, accuracy: 0.5)
    }


    func testChannelProgressReachesTheOwnerWithoutAnOrdinaryViewingOrBookmark() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 300_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.browse()
        let item = try XCTUnwrap(owner.items.first)
        let launch = UUID()
        var request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                     startMS: 35_000, extension: "mp4")
        request.channelLaunchID = launch
        try await owner.play(request)
        try await eventually(seconds: 12) { (owner.channelPosition?.positionMS ?? 0) >= 36_000 }
        owner.pause()
        let sample = try XCTUnwrap(owner.channelPosition)
        XCTAssertEqual(sample.id, launch)
        XCTAssertFalse(sample.ended)
        XCTAssertGreaterThan(try XCTUnwrap(sample.durationMS), 119_000)
        owner.stopPlayback()
        await owner.progressWritten()
        await owner.checkpointsWritten()
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
        let scope = try WriteScope(identity)
        XCTAssertTrue(try owner.writes.store.pending(OrdinaryViewing.name, in: scope).isEmpty)
        try await owner.play(item)
        XCTAssertEqual(owner.playback.request?.startMS, 0)
        XCTAssertNil(owner.channelPosition)
        try await eventually(seconds: 10) { !fixture.progressWrites.isEmpty }
    }

    func testChannelEndChecksTheDecoderTimeBeforeFillingInTheDuration() throws {
        let lastClock = try XCTUnwrap(NativePlaybackProgress.Sample(
            positionUS: 596_000_000, durationUS: 600_000_000, terminal: .heartbeat))
        let finalFrame = try XCTUnwrap(NativePlaybackProgress.Sample(
            positionUS: 599_955_000, durationUS: 600_000_000, terminal: .heartbeat))
        XCTAssertTrue(lastClock.shortOfChannelEnd)
        XCTAssertFalse(finalFrame.shortOfChannelEnd)
        XCTAssertFalse(try XCTUnwrap(NativePlaybackProgress.Sample(
            positionUS: 120_000_000, durationUS: nil, terminal: .eof)).shortOfChannelEnd)
    }

    func testAnEarlyAVPlayerEndKeepsTheChannelAtTheLastFrameForRecovery() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        var request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                     startMS: 7_000, extension: "mp4")
        let launch = UUID()
        request.channelLaunchID = launch
        try await owner.play(request)
        // Deliver a real didPlayToEnd notification with five seconds of
        // the media left. The item's duration still covers the whole movie.
        let item = try XCTUnwrap(owner.player.currentItem)
        item.forwardPlaybackEndTime = CMTime(seconds: 11, preferredTimescale: 600)
        try await eventually(seconds: 20) { owner.playbackStop != nil || owner.playback.phase == .ended }
        await owner.progressWritten()
        XCTAssertEqual(owner.playbackStop, .streamFailed)
        XCTAssertNotEqual(owner.playback.phase, .ended)
        let last = try XCTUnwrap(owner.channelPosition)
        XCTAssertEqual(last.id, launch)
        XCTAssertFalse(last.ended)
        XCTAssertEqual(Double(last.positionMS), 11_000, accuracy: 500)
        XCTAssertGreaterThan(try XCTUnwrap(last.durationMS), 15_000)
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
    }

    func testLocalChannelEndKeepsAnEpisodeWhosePacketsStopEarly() async throws {
        let sample = try await localChannelEnd(bytes: MatchedAudioFixture.earlyEndMatroska(), startMS: 9_000)
        XCTAssertEqual(sample.stop, .streamFailed)
        XCTAssertFalse(sample.position.ended)
        XCTAssertGreaterThan(sample.position.positionMS, 10_000)
        XCTAssertLessThan(sample.position.positionMS, 14_000)
    }

    func testLocalChannelEndCompletesAnIntactEpisode() async throws {
        let sample = try await localChannelEnd(bytes: MatchedAudioFixture.load().mkv, startMS: 14_000)
        XCTAssertNil(sample.stop)
        XCTAssertTrue(sample.position.ended)
        XCTAssertEqual(sample.position.positionMS, sample.position.durationMS)
    }

    private func localChannelEnd(bytes: Data, startMS: UInt64) async throws
        -> (position: NativeChannelPosition, stop: NativePlaybackStop?) {
        let origin = try AuthenticatedPlaybackFixture(bytes: bytes)
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let launch = UUID()
        var request = productRequest(file: origin.mediaID, kind: .episode, authority: identity.authority,
                                     startMS: startMS, extension: "mkv")
        request.channelLaunchID = launch
        try await owner.play(request)
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually(seconds: 25) { owner.playbackStop != nil || owner.playback.phase == .ended }
        await owner.progressWritten()
        let sample = try XCTUnwrap(owner.channelPosition)
        XCTAssertEqual(sample.id, launch)
        XCTAssertGreaterThan(try XCTUnwrap(sample.durationMS), 17_000)
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
        return (sample, owner.playbackStop)
    }

    func testChannelEndCarriesTheActualDurationAndSurvivesEngineRelease() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        var request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                     startMS: 13_000, extension: "mp4")
        let launch = UUID()
        request.channelLaunchID = launch
        try await owner.play(request)
        try await eventually(seconds: 20) { owner.playback.phase == .ended }
        await owner.progressWritten()
        let end = try XCTUnwrap(owner.channelPosition)
        XCTAssertEqual(end.id, launch)
        XCTAssertTrue(end.ended)
        XCTAssertEqual(end.positionMS, end.durationMS)
        XCTAssertGreaterThan(end.positionMS, 15_000)
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
    }

    // MARK: - Helpers

    private func signedInOwner(_ origin: AuthenticatedPlaybackFixture) async throws -> (NativeAuthorityOwner, HintConnection) {
        let fixture = HintConnection()
        fixture.playback = (origin, try await origin.start())
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await signIn(owner, as: "alice")
        return (owner, fixture)
    }
    private func signIn(_ owner: NativeAuthorityOwner, as user: String) async throws {
        try await owner.login(username: user, password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
    }
    private func productRequest(file: UUID, kind: NativePlaybackKind, authority: Authority, startMS: UInt64,
                                extension name: String) -> NativePlaybackRequest {
        NativePlaybackRequest(authority: authority, file: file, logical: UUID(), kind: kind, title: "Fixture movie",
                              startMS: startMS, facts: EngineFacts(fileExtension: name, videoCodec: "h264", audioCodec: nil,
                                                                   colorTransfer: nil, localEngine: true, primaryRefused: false))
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
    private func eventually(seconds: Double = 5, _ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<Int(seconds * 50) {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled playback transition did not complete")
        throw NativeRequestError.stale
    }
}

private extension ViewingObservation {
    var position: Double { Double(position_ms) / 1_000 }
    var duration: Double { Double(duration_ms ?? 0) / 1_000 }
}
#endif
