import AVFoundation
import Foundation
import SwiftUI
import UIKit
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Play from Detail over a fake owner, shell layer and session seam: Rust's
/// play intent decides the start, the shell's playback layer opens and
/// closes, the owner gets the file to play, and failures become the player's
/// copy. No network, owner or audio session.
final class PlayerControllerTests: XCTestCase {
    private typealias H = PlayerHarness

    @MainActor
    func testRecoveredStartRemainsAnExplicitSoloStartOnRetryAndClearsOnClose() async throws {
        let harness = PlayerHarness()
        var request = H.request(start: .at(seconds: 55))
        let target = DetailPlayable(target: request.target, subject: request.subject, title: request.title,
                                    coordinates: .init(season: 1, episode: 3), progress: .absent)
        let old = PlaceReturn(target: target, revision: "cut", positionMS: 611_000)
        request.originalPlace = old
        harness.controller.playInParty(request)
        XCTAssertFalse(harness.controller.presented)
        harness.owner.playError = PlaybackTransportError.staleAuthority
        harness.controller.play(request)
        try await playerEventually { harness.controller.status == .failed(.accessLapsed) }
        harness.owner.playError = nil
        harness.controller.retry()
        try await playerEventually { harness.owner.plays.count == 2 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 55_000)
        XCTAssertEqual(harness.owner.plays.last?.startPaused, false)
        harness.owner.phase = .playing
        try await playerEventually { harness.controller.originalPlace == old }
        let generation = harness.controller.playbackGeneration
        harness.controller.close()
        let resumed = await harness.controller.restore(old, generation: generation)
        XCTAssertFalse(resumed)
        XCTAssertNil(harness.controller.originalPlace)
        XCTAssertEqual(harness.owner.plays.count, 2)
    }

    @MainActor
    func testStoryShortcutStartsPausedReportsUnavailableAndDoesNotFollowTheNextStart() async throws {
        let harness = PlayerHarness()
        var request = H.request(start: .at(seconds: 754))
        request.catchUp = true
        harness.controller.playInParty(request)
        XCTAssertFalse(harness.controller.presented)
        harness.controller.play(request)
        try await playerEventually { harness.owner.plays.count == 1 }
        let played = try XCTUnwrap(harness.owner.plays.first)
        XCTAssertTrue(played.startPaused && played.storyStart)
        XCTAssertEqual(played.startMS, 754_000)
        XCTAssertNil(harness.controller.partySource)
        harness.owner.phase = .paused
        try await playerEventually { harness.controller.catchUpNotice != nil }
        XCTAssertFalse(harness.controller.catchingUp)
        XCTAssertEqual(harness.owner.resumes, 0)
        XCTAssertTrue(harness.owner.seeks.isEmpty)
        XCTAssertEqual(harness.controller.partySource?.storyStart, false)
        harness.controller.close()
        request.catchUp = false
        harness.controller.play(request)
        try await playerEventually { harness.owner.plays.count == 2 }
        XCTAssertFalse(harness.owner.plays[1].startPaused)
        XCTAssertFalse(harness.owner.plays[1].storyStart)
        XCTAssertNil(harness.controller.catchUpNotice)
        harness.controller.close()
    }

    @MainActor
    func testTimingTheReadLeavesExplicitStartsAndClosedLookupsAlone() async throws {
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let harness = PlayerHarness()
        let path = MediaProgressRead.path(H.item)
        harness.server.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress)
        harness.server.held = [path]
        harness.controller.play(H.request())
        try await playerEventually { harness.server.waitingCount == 1 }
        harness.controller.close()
        harness.server.release()
        try await playerEventually { capture.events.contains { $0.phase == .progressLookup } }
        XCTAssertTrue(harness.owner.plays.isEmpty)
        XCTAssertEqual(capture.events.map(\.outcome), [.cancelled, .cancelled])

        harness.controller.play(H.request(start: .at(seconds: 754)))
        try await playerEventually { harness.owner.plays.count == 1 }
        XCTAssertEqual(harness.owner.plays.first?.startMS, 754_000)
        XCTAssertTrue(harness.owner.receivedTap)
        XCTAssertEqual(harness.server.paths(), [path])
        let events = capture.events
        XCTAssertEqual(events.map(\.phase), [.playRequest, .progressLookup, .playRequest])
        XCTAssertEqual(events.map(\.use), [.first, .first, .repeatUse])
        XCTAssertEqual(events.last?.outcome, .completed)
        let json = String(decoding: try JSONEncoder().encode(events), as: UTF8.self)
        for value in [path, H.item, H.file, "In Perpetuity", "754000", "progress/"] {
            XCTAssertFalse(json.localizedCaseInsensitiveContains(value))
        }
        harness.controller.close()
        // Close synchronously before the MainActor task can hand off to
        // the owner. A stale task must neither open a file nor report launch.
        harness.controller.play(H.request(start: .fromBeginning))
        harness.controller.close()
        try await playerEventually { capture.events.count == 4 }
        XCTAssertEqual(harness.owner.plays.count, 1)
        XCTAssertEqual(capture.events.last?.outcome, .cancelled)
    }

    @MainActor
    func testCloseBeforeProgressTaskStartsDoesNotRequestOrTimeAReadInTheNextSession() async throws {
        let harness = PlayerHarness()
        let first = PlaybackProbeCapture()
        first.start()
        defer { first.stop() }
        harness.controller.play(H.request())
        harness.controller.close()
        // Replace the sink before either MainActor task gets a turn.
        let next = PlaybackProbeCapture()
        next.start()
        defer { next.stop() }
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        await Task.yield()
        XCTAssertTrue(harness.server.paths().isEmpty)
        XCTAssertEqual(first.events.map(\.phase), [.playRequest])
        XCTAssertEqual(first.events.map(\.outcome), [.cancelled])
        XCTAssertEqual(next.events.map(\.phase), [.playRequest])
        XCTAssertEqual(next.events.map(\.outcome), [.completed])
        harness.controller.close()
    }

    @MainActor
    func testABlockedGateShowsRustsCopyAndNeverReachesTheOwner() async throws {
        let harness = PlayerHarness()
        harness.readiness.readiness = Readiness(networkActions: true, networkMessage: nil, substrate: false)
        harness.controller.play(H.request())
        guard case .failed(.refused(let copy)) = harness.controller.status else {
            return XCTFail("expected Rust's refusal, got \(harness.controller.status)")
        }
        XCTAssertEqual(copy, launchGate(readiness: harness.readiness.readiness).blockedCopy)
        XCTAssertFalse(harness.controller.canRetry)
        XCTAssertTrue(harness.layers.started.isEmpty)
        XCTAssertTrue(harness.owner.plays.isEmpty)
        XCTAssertTrue(harness.server.requests.isEmpty)
    }

    /// Whoever starts a title sees at once that there is no connection, and can try again.
    @MainActor
    func testAStartFromItsPageDoesNotWaitForAServerThatIsAway() async throws {
        let harness = PlayerHarness()
        let player = harness.controller
        harness.readiness.readiness = FakePlayerReadiness.offline
        player.play(H.request(start: .fromBeginning))
        XCTAssertEqual(player.status, .failed(.offline("No connection to Ferrex")))
        XCTAssertFalse(player.awaitsServer)
        XCTAssertTrue(player.canRetry)
        player.retry()
        XCTAssertEqual(player.status, .failed(.offline("No connection to Ferrex")), "It says so each time")
        XCTAssertTrue(harness.owner.plays.isEmpty)
        harness.readiness.readiness = FakePlayerReadiness.online
        player.retry()
        try await playerEventually { harness.owner.plays.count == 1 }
        player.close()
    }

    @MainActor
    func testASavedStartReadsTheServersProgressFreshAndStartsThere() async throws {
        let harness = PlayerHarness()
        harness.server.answer(MediaProgressRead.path(H.item), corpus: ClientCoreCorpus.mediaProgressInProgress)
        // The page's own progress fact is stale: Play reads it again.
        harness.controller.play(H.request(progress: .absent))
        XCTAssertTrue(harness.controller.presented)
        try await playerEventually { !harness.owner.plays.isEmpty }
        XCTAssertEqual(harness.server.paths(), [MediaProgressRead.path(H.item)])
        let played = try XCTUnwrap(harness.owner.plays.first)
        XCTAssertEqual(played.startMS, 1_800_000, "the recorded 30:00 of 2:00:00 resumes")
        XCTAssertEqual(played.file, UUID(uuidString: H.file))
        XCTAssertEqual(played.logical, UUID(uuidString: H.item))
        XCTAssertEqual(played.kind, .episode)
        XCTAssertEqual(played.title, "In Perpetuity")
        XCTAssertEqual(played.authority, CorpusSession.identity().authority)
        XCTAssertEqual(played.facts.fileExtension, "mkv")
        XCTAssertEqual(played.facts.videoCodec, "h264")
        XCTAssertEqual(played.facts.audioCodec, "dca")
        XCTAssertEqual(harness.layers.started, [H.caller])
    }

    @MainActor
    func testAnUnreadableProgressStartsAtZeroAndAnUnauthorizedOneNeverLaunches() async throws {
        let unreadable = PlayerHarness()
        unreadable.server.answer(MediaProgressRead.path(H.item), NativeResponse(status: 503))
        unreadable.controller.play(H.request())
        try await playerEventually { !unreadable.owner.plays.isEmpty }
        XCTAssertEqual(unreadable.owner.plays.first?.startMS, 0)

        let unauthorized = PlayerHarness()
        unauthorized.server.answer(MediaProgressRead.path(H.item), NativeResponse(status: 401))
        unauthorized.controller.play(H.request())
        try await playerEventually { !unauthorized.controller.presented }
        XCTAssertTrue(unauthorized.owner.plays.isEmpty)
        XCTAssertTrue(unauthorized.layers.started.isEmpty)
    }

    @MainActor
    func testFromTheBeginningAndAnExplicitStartSkipTheRead() async throws {
        let harness = PlayerHarness()
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 0)
        XCTAssertEqual(harness.owner.plays.last?.intent, .replayFromBeginning)
        harness.controller.play(H.request(start: .at(seconds: 754)))
        try await playerEventually { harness.owner.plays.count == 2 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 754_000)
        XCTAssertEqual(harness.owner.plays.last?.intent, .resume)
        XCTAssertTrue(harness.server.requests.isEmpty)
        XCTAssertEqual(harness.owner.stops, 1, "the second Play replaced the first")
        XCTAssertEqual(harness.layers.ended.count, 1)
    }

    @MainActor
    func testClosingOrASessionChangeDuringTheReadDropsItsResult() async throws {
        let closed = PlayerHarness()
        let path = MediaProgressRead.path(H.item)
        closed.server.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress)
        closed.server.held = [path]
        closed.controller.play(H.request())
        try await playerEventually { closed.server.waitingCount == 1 }
        XCTAssertEqual(closed.controller.status, .resolving(resolvingCopy().en))
        closed.controller.close()
        closed.server.release()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertTrue(closed.owner.plays.isEmpty, "a closed player launched")
        XCTAssertFalse(closed.controller.presented)

        let switched = PlayerHarness()
        switched.server.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress)
        switched.server.held = [path]
        switched.controller.play(H.request())
        try await playerEventually { switched.server.waitingCount == 1 }
        switched.controller.follow(.ready(H.scope(epoch: 2)))
        switched.server.release()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertTrue(switched.owner.plays.isEmpty, "a read from the old session launched")
        XCTAssertFalse(switched.controller.presented)

        let pending = PlayerHarness()
        pending.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { pending.owner.plays.count == 1 }
        pending.controller.follow(.pending) // a reconnect or an outage keeps playing
        XCTAssertTrue(pending.controller.presented)
        pending.controller.follow(.signedOut)
        XCTAssertFalse(pending.controller.presented)
        XCTAssertEqual(pending.owner.stops, 1)
    }

    @MainActor
    func testALaunchFromAPageNoLongerOnTopIsAbandoned() async throws {
        let harness = PlayerHarness()
        harness.layers.callerOnTop = false
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { !harness.controller.presented }
        XCTAssertEqual(harness.layers.started, [H.caller])
        XCTAssertTrue(harness.owner.plays.isEmpty)
    }

    @MainActor
    func testThePlayerFollowsTheOwnerAndEndsTheLayerOnCloseEndOrNavigation() async throws {
        let harness = PlayerHarness()
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.position = PlaybackPosition(seconds: 12, duration: 3_300, playing: true)
        harness.owner.phase = .playing
        try await playerEventually { harness.controller.status == .playing }
        harness.owner.phase = .paused
        try await playerEventually { harness.controller.status == .paused }
        harness.owner.phase = .buffering
        try await playerEventually { harness.controller.status == .buffering }

        // The end of the file stops the owner and tells the page. The layer stays for what comes next.
        let revision = harness.controller.changes.revision
        harness.owner.phase = .ended
        try await playerEventually { harness.controller.cut.stage != nil }
        XCTAssertTrue(harness.controller.presented)
        XCTAssertTrue(harness.layers.ended.isEmpty)
        XCTAssertEqual(harness.owner.stops, 1)
        try await playerEventually { harness.controller.changes.revision > revision }
        harness.controller.close()
        XCTAssertFalse(harness.controller.presented)
        XCTAssertEqual(harness.layers.ended, [1])
        XCTAssertEqual(harness.owner.stops, 1)

        // Navigation stopping the layer (Back over the player) stops the owner.
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 2 }
        harness.controller.stopPlayback(99) // another layer: ignored
        XCTAssertTrue(harness.controller.presented)
        harness.controller.stopPlayback(2)
        XCTAssertFalse(harness.controller.presented)
        XCTAssertEqual(harness.owner.stops, 2)
        XCTAssertEqual(harness.layers.ended, [1], "Rust already closed the layer it stopped")

        // Closing stops the owner and ends the layer.
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 3 }
        let beforeClose = harness.controller.changes.revision
        harness.controller.close()
        XCTAssertEqual(harness.owner.stops, 3)
        XCTAssertEqual(harness.layers.ended, [1, 3])
        XCTAssertEqual(harness.controller.status, .idle)
        try await playerEventually { harness.controller.changes.revision > beforeClose }
    }

    @MainActor
    func testAStreamLostAfterPlayingRetriesFromWhereItStopped() async throws {
        let harness = PlayerHarness()
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.position = PlaybackPosition(seconds: 42, duration: 3_300, playing: true)
        harness.owner.phase = .playing
        try await playerEventually { harness.controller.status == .playing }
        harness.owner.position = nil
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.streamFailed)
        try await playerEventually { harness.controller.status == .failed(.streamLost(positionSeconds: 42)) }
        XCTAssertTrue(harness.controller.presented, "the failure panel stays up")
        XCTAssertTrue(harness.controller.canRetry)
        XCTAssertEqual(harness.layers.ended, [1])
        harness.controller.retry()
        try await playerEventually { harness.owner.plays.count == 2 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 42_000)
        XCTAssertTrue(harness.server.requests.isEmpty, "an explicit start reads nothing")
    }

    @MainActor
    func testAdmissionRefusalsAndUnplayableFilesShowTheirCopy() async throws {
        let missing = PlayerHarness()
        missing.owner.playError = PlaybackTransportError.ticketRefused(status: 404)
        missing.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { missing.controller.status == .failed(.missingFile) }
        XCTAssertFalse(missing.controller.canRetry)

        let unplayable = PlayerHarness()
        unplayable.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { unplayable.owner.plays.count == 1 }
        unplayable.owner.engine = nil
        unplayable.owner.phase = .stopped(.unplayable(engine: .local))
        try await playerEventually { unplayable.controller.status == .failed(.unplayable(detail: "MKV, h264, dca")) }
        XCTAssertEqual(PlayerFailure.unplayable(detail: "MKV, h264, dca").message,
                       "This device can't play this file (MKV, h264, dca).")

        let parked = PlayerHarness()
        parked.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { parked.owner.plays.count == 1 }
        parked.owner.phase = .stopped(.parked)
        try await playerEventually { parked.controller.status == .paused }
        parked.controller.togglePlay()
        XCTAssertEqual(parked.owner.resumes, 1, "Play loads a parked item again")
    }

    @MainActor
    func testThePageReadsAgainOnlyOnceTheLastProgressWriteIsAnswered() async throws {
        let harness = PlayerHarness()
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.position = PlaybackPosition(seconds: 600, duration: 3_300, playing: true)
        harness.owner.phase = .playing
        try await playerEventually { harness.controller.status == .playing }
        harness.owner.holdProgress = true
        let revision = harness.controller.changes.revision
        harness.controller.close()
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(harness.controller.changes.revision, revision, "the page read again before the last write was answered")
        harness.owner.answerProgress()
        try await playerEventually { harness.controller.changes.revision > revision }

        // A write that never answers holds the page's read at most `progressWait`.
        harness.controller.progressWait = .milliseconds(200)
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 2 }
        harness.owner.holdProgress = true
        let held = harness.controller.changes.revision
        harness.controller.close()
        try await playerEventually("a hung write held the page") { harness.controller.changes.revision > held }
        harness.owner.answerProgress()
    }

    @MainActor
    func testAnAdmissionTheOwnerDroppedOffersRetryAndTheSessionsEndClosesIt() async throws {
        // A withdrawal the session survives (a token rotation, a lapsed lease)
        // interrupts the admission: the owner throws stale and keeps nothing.
        let harness = PlayerHarness()
        harness.owner.playError = PlaybackTransportError.staleAuthority
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.controller.status == .failed(.accessLapsed) }
        XCTAssertTrue(harness.controller.presented)
        XCTAssertTrue(harness.controller.canRetry)
        harness.owner.playError = nil
        harness.controller.retry()
        try await playerEventually { harness.owner.plays.count == 2 }
        try await playerEventually { harness.controller.status == .loading }

        // The session ending during an admission closes the player instead.
        let ended = PlayerHarness()
        ended.owner.playError = PlaybackTransportError.staleAuthority
        ended.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { ended.owner.plays.count == 1 }
        ended.controller.follow(.signedOut)
        try await playerEventually { !ended.controller.presented }
        XCTAssertEqual(ended.controller.status, .idle)
    }

    @MainActor
    func testAFilmWithdrawnWhileItIsLoadedAgainOffersRetry() async throws {
        let harness = PlayerHarness()
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        let steps: [(NativePlaybackState.Phase, PlayerController.Status)] = [
            (.playing, .playing), (.loading, .loading), (.idle, .failed(.accessLapsed))
        ]
        for (phase, status) in steps {
            harness.owner.phase = phase
            try await playerEventually { harness.controller.status == status }
        }
        XCTAssertTrue(harness.controller.canRetry)
    }

    @MainActor
    func testASourceSaysWhatItIsOrWhyItCannotPlay() {
        XCTAssertEqual(SourceSample.olive.line, "Director's cut, 1 h 56 min · 4K HDR · HEVC · 62 Mb/s")
        XCTAssertEqual(SourceSample.bob.line, "Does not answer")
        XCTAssertEqual(SourceSample.here.line, "")
        XCTAssertEqual(FilmSource(file: "", name: "", about: "1080p").line, "1080p")
        XCTAssertEqual(SourceSample.olive.invitation, "Play from Aunt Olive")
        XCTAssertEqual(SourceSample.here.invitation, "Play from this server")
    }

    @MainActor
    func testAnotherSourceIsChosenWhileTheFilmGoesOn() async throws {
        let harness = PlayerHarness()
        let player = harness.controller
        harness.owner.film = NativeFilmView(details: [], scale: nil)
        player.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        XCTAssertNil(harness.owner.plays[0].source)
        harness.owner.phase = .playing
        try await playerEventually { player.status == .playing }
        XCTAssertEqual(player.film?.sources, [], "one file is no choice")
        harness.owner.film = SourceSample.film
        XCTAssertEqual(player.film?.sources, SourceSample.all)

        let generation = player.playbackGeneration
        // One that did not answer before is worth another try.
        try await player.chooseSource(SourceSample.bob.file, generation: generation)
        XCTAssertEqual(harness.owner.chosenSources, [SourceSample.bob.file])
        XCTAssertEqual(player.status, .playing)
        XCTAssertEqual(harness.owner.plays.count, 1)
        XCTAssertEqual(harness.owner.stops, 0)
        try await player.chooseSource(SourceSample.here.file, generation: generation - 1)
        XCTAssertEqual(harness.owner.chosenSources.count, 1, "that was for the film before")
    }

    @MainActor
    func testAnOfferedSourcePlaysFromTheSamePlaceAndIsPickedOnce() async throws {
        let harness = PlayerHarness()
        let player = harness.controller
        let sentence = "Nothing comes from Aunt Olive right now. Uncle Bob has it in 720p."
        harness.owner.playError = PlaybackTransportError.unsupported(sentence)
        harness.owner.film = SourceSample.film
        player.play(H.request(start: .at(seconds: 754)))
        try await playerEventually { player.status == .failed(.refused(sentence)) }
        XCTAssertNil(player.offer, "there are sources, but none that would play")
        XCTAssertFalse(player.canRetry)

        harness.owner.offer = SourceSample.bob
        player.play(H.request(start: .at(seconds: 754)))
        try await playerEventually { harness.owner.plays.count == 2 && player.status == .failed(.refused(sentence)) }
        XCTAssertEqual(player.offer, SourceSample.bob)
        XCTAssertNil(harness.owner.plays[1].source, "the viewer has not agreed yet")
        harness.owner.offer = nil
        harness.owner.playError = PlaybackTransportError.ticketUnavailable
        player.playOffer()
        XCTAssertNil(player.offer)
        try await playerEventually { player.status == .failed(.network) }
        harness.owner.playError = nil
        player.retry()
        try await playerEventually { harness.owner.plays.count == 4 }
        XCTAssertEqual(harness.owner.plays[2...].map(\.source), [SourceSample.bob.file, SourceSample.bob.file],
                       "the server has not heard of it before")
        XCTAssertEqual(harness.owner.plays[3].startMS, 754_000)

        // It breaks off later. Retry goes by what the server remembers, and an offer by what it says now.
        let choices: [FilmSource?] = [nil, SourceSample.olive]
        for source in choices {
            let count = harness.owner.plays.count
            harness.owner.position = PlaybackPosition(seconds: 900, duration: 3_300, playing: true)
            harness.owner.phase = .playing
            try await playerEventually { player.status == .playing }
            harness.owner.position = nil
            harness.owner.engine = nil
            harness.owner.offer = SourceSample.olive
            harness.owner.phase = .stopped(.refused(sentence, again: true))
            try await playerEventually { player.status == .failed(.ended(sentence)) }
            XCTAssertTrue(player.canRetry)
            XCTAssertEqual(player.offer, SourceSample.olive)
            if source == nil { player.retry() } else { player.playOffer() }
            try await playerEventually { harness.owner.plays.count == count + 1 }
            XCTAssertEqual(harness.owner.plays[count].source, source?.file)
            XCTAssertEqual(harness.owner.plays[count].startMS, 900_000)
        }

        // Nothing of it belongs to a title that the owner was never asked for.
        player.close()
        harness.readiness.readiness = Readiness(networkActions: true, networkMessage: nil, substrate: false)
        player.play(H.request(start: .fromBeginning))
        guard case .failed(.refused) = player.status else { return XCTFail("\(player.status)") }
        XCTAssertNil(player.offer)
    }

    /// Another cut has something else at that place.
    @MainActor
    func testAFoundPlaceNeedsTheFileThatItWasFoundIn() async throws {
        let harness = PlayerHarness()
        let player = harness.controller
        var request = H.request(start: .at(seconds: 754))
        request.fromPlace = true
        harness.owner.playError = PlaybackTransportError.ticketUnavailable
        player.play(request)
        try await playerEventually { player.status == .failed(.network) }
        harness.owner.playError = nil
        player.retry()
        try await playerEventually { harness.owner.plays.count == 2 && player.status == .loading }
        XCTAssertEqual(harness.owner.plays.map(\.together), [true, true])
        XCTAssertEqual(harness.owner.together, [], "it is not there yet")
        harness.owner.position = PlaybackPosition(seconds: 754, duration: 3_300, playing: true)
        harness.owner.phase = .playing
        try await playerEventually { harness.owner.together == [false] }

        // From there on the viewer can have chosen another source.
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.streamFailed)
        try await playerEventually { player.canRetry }
        player.retry()
        try await playerEventually { harness.owner.plays.count == 3 }
        XCTAssertFalse(harness.owner.plays[2].together)
    }

    /// Story knows its scenes by the times in the title's own file.
    @MainActor
    func testStoryRestsWhileAnotherFilePlays() async throws {
        let harness = PlayerHarness()
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.phase = .playing
        try await playerEventually { harness.controller.status == .playing }
        XCTAssertTrue(harness.controller.story.permitted())
        harness.owner.otherFile = SourceSample.bob.file
        XCTAssertFalse(harness.controller.story.permitted())
        harness.owner.otherFile = nil
        XCTAssertTrue(harness.controller.story.permitted())
    }

    @MainActor
    func testControlsSeekWithinTheItem() async throws {
        let harness = PlayerHarness()
        harness.controller.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.position = PlaybackPosition(seconds: 5, duration: 100, playing: true)
        harness.owner.phase = .playing
        try await playerEventually { harness.controller.status == .playing }
        harness.controller.skip(by: -10)
        harness.controller.skip(by: 30)
        harness.controller.seek(to: 250)
        XCTAssertEqual(harness.owner.seeks, [0, 35, 100])
        harness.controller.togglePlay()
        XCTAssertEqual(harness.owner.pauses, 1)
    }

    @MainActor
    func testEpisodeJumpUsesAnAuthorizedFileAndKeepsTheOriginalLayer() async throws {
        let series = LibraryFixtures.id(39)
        let show = DetailSeries(id: series, library: CorpusSession.shows, title: "Show")
        var request = H.request(start: .fromBeginning)
        request.subject.series = series
        let current = DetailEpisode(id: H.item, library: CorpusSession.shows, series: series, seasonNumber: 1,
                                    episodeNumber: 3, title: request.title, file: request.subject.file)
        var next = current
        next.id = LibraryFixtures.id(0x402)
        next.file?.id = LibraryFixtures.id(0x922)
        next.seasonNumber = 2
        next.episodeNumber = 1
        next.title = "Next season"
        var otherLibrary = current
        otherLibrary.id = LibraryFixtures.id(0x403)
        otherLibrary.library = CorpusSession.movies
        var special = current
        special.id = LibraryFixtures.id(0x404)
        special.seasonNumber = 0
        var unavailable = current
        unavailable.id = LibraryFixtures.id(0x405)
        unavailable.file = nil
        let record = DetailRecord.series(show, seasons: [], episodes: .available(
            [next, special, unavailable, otherLibrary, current, next]))
        let records = FakeDetailRecords([.loaded(record, freshness: .fresh)])
        let harness = H(records: records)
        let player = harness.controller
        player.play(request)
        try await playerEventually { player.episodes != nil }
        harness.owner.phase = .playing
        try await playerEventually { player.status == .playing }
        XCTAssertEqual(player.episodes?.entries.map(\.id), [H.item, next.id])
        let initial = player.playbackGeneration
        player.jump(to: 1, generation: initial)
        try await playerEventually { harness.owner.plays.count == 2 }
        harness.owner.phase = .paused
        try await playerEventually { player.status == .paused }
        let second = try XCTUnwrap(harness.owner.plays.last)
        XCTAssertEqual(second.logical.uuidString.lowercased(), next.id)
        XCTAssertEqual(second.file.uuidString.lowercased(), next.file?.id)
        XCTAssertEqual(second.startMS, 0)
        XCTAssertEqual(records.requested.count, 1)
        XCTAssertEqual(harness.layers.started, [H.caller])
        XCTAssertTrue(harness.layers.ended.isEmpty)
        player.jump(to: 0, generation: initial)
        player.setRate(2, generation: initial)
        XCTAssertEqual(player.episodes?.index, 1)
        XCTAssertEqual(harness.owner.rate, 1)
        player.close()
        XCTAssertEqual(harness.layers.ended, [1])
    }

    @MainActor
    func testDragSurvivesPlaybackTicksAndAStallThenSeeksOnce() async throws {
        let harness = H()
        let player = harness.controller
        player.play(H.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.position = PlaybackPosition(seconds: 10, duration: 3_300, playing: true)
        harness.owner.phase = .playing
        try await playerEventually { player.status == .playing }
        let host = UIHostingController(rootView: PlayerScreen(controller: player))
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let container = UIViewController()
        window.rootViewController = container
        window.isHidden = false
        container.addChild(host)
        container.view.addSubview(host.view)
        host.view.frame = CGRect(x: 0, y: 0, width: 320, height: 568)
        host.didMove(toParent: container)
        defer { player.close(); window.isHidden = true }
        func slider(in view: UIView) -> PlayerSlider? {
            if let found = view as? PlayerSlider { return found }
            for child in view.subviews {
                if let found = slider(in: child) { return found }
            }
            return nil
        }
        host.view.layoutIfNeeded()
        try await playerEventually { slider(in: host.view)?.window != nil }
        let bar = try XCTUnwrap(slider(in: host.view))
        XCTAssertTrue(bar.isEnabled)
        let point = bar.convert(CGPoint(x: bar.bounds.midX, y: bar.bounds.midY), to: host.view)
        let hit = try XCTUnwrap(host.view.hitTest(point, with: nil))
        XCTAssertTrue(hit === bar || hit.isDescendant(of: bar), "the overlay intercepted the scrubber")
        bar.sendActions(for: .touchDown)
        bar.value = 1_245
        bar.sendActions(for: .valueChanged)
        // Hold across auto-hide, a size change and a new decoder position.
        try await Task.sleep(for: .milliseconds(4_200))
        host.view.frame = CGRect(x: 0, y: 0, width: 568, height: 320)
        harness.owner.position = PlaybackPosition(seconds: 12, duration: 3_300, playing: false)
        harness.owner.phase = .buffering
        try await playerEventually { player.status == .buffering }
        host.view.layoutIfNeeded()
        XCTAssertTrue(slider(in: host.view) === bar)
        let bounds = bar.convert(bar.bounds, to: host.view)
        XCTAssertTrue(host.view.bounds.contains(bounds))
        XCTAssertGreaterThanOrEqual(bounds.height, 44)
        XCTAssertEqual(bar.value, 1_245)
        XCTAssertTrue(harness.owner.seeks.isEmpty)
        bar.sendActions(for: .touchUpOutside)
        XCTAssertEqual(harness.owner.seeks, [1_245])
        bar.sendActions(for: .touchDown)
        bar.value = 200
        bar.sendActions(for: .valueChanged)
        bar.sendActions(for: .touchCancel)
        XCTAssertEqual(harness.owner.seeks, [1_245])
    }

    @MainActor
    func testThePlayerScreenRendersEveryState() async throws {
        let harness = PlayerHarness()
        let host = UIHostingController(rootView: PlayerScreen(controller: harness.controller))
        host.view.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        host.view.layoutIfNeeded()
        harness.server.answer(MediaProgressRead.path(H.item), corpus: ClientCoreCorpus.mediaProgressInProgress)
        harness.server.held = [MediaProgressRead.path(H.item)]
        harness.owner.film = SourceSample.film
        harness.controller.play(H.request())
        try await playerEventually { harness.server.waitingCount == 1 }
        host.view.layoutIfNeeded()
        harness.server.release()
        try await playerEventually { harness.owner.plays.count == 1 }
        for phase: NativePlaybackState.Phase in [.loading, .buffering, .playing, .paused] {
            harness.owner.position = PlaybackPosition(seconds: 61, duration: 3_300, playing: phase == .playing)
            harness.owner.phase = phase
            try await Task.sleep(for: .milliseconds(30))
            host.view.layoutIfNeeded()
        }
        harness.owner.offer = SourceSample.bob
        harness.owner.phase = .stopped(.refused("Nothing comes from Aunt Olive right now.", again: true))
        try await playerEventually { harness.controller.canRetry && harness.controller.offer != nil }
        host.view.layoutIfNeeded()
        XCTAssertNotNil(host.view)
    }
}

/// The failure table: what each refusal or stop says and whether Retry helps.
final class PlayerFailureTests: XCTestCase {
    func testAdmissionErrorsMapToAndroidsCopy() {
        let cases: [(PlaybackTransportError, PlayerFailure)] = [
            (.proxyIsolationUnavailable, .proxyIsolation),
            (.notAllowed, .notAllowed),
            (.ticketRefused(status: 401), .signInExpired),
            (.ticketRefused(status: 403), .accessRefused),
            (.ticketRefused(status: 404), .missingFile),
            (.ticketRefused(status: 410), .gone),
            (.ticketRefused(status: 418), .refusedStatus(418)),
            (.ticketRefused(status: 503), .refusedStatus(503)),
            (.streamRefused(status: 503), .refusedStatus(503)),
            (.ticketUnavailable, .network),
            (.tooSlow, .tooSlow),
            (.streamFailed, .unplayable(detail: "MKV")),
            (.unsupported("This device cannot play AC-4 sound"), .refused("This device cannot play AC-4 sound")),
            (.busy("The server is busy"), .ended("The server is busy")),
            (.renewalFailed, .failed),
        ]
        for (error, expected) in cases {
            XCTAssertEqual(PlayerFailure(admission: error, detail: "MKV"), expected, "\(error)")
        }
        XCTAssertEqual(cases.map(\.1).filter(\.isAbsence), [.network], "whatever the server says itself, it is there")
        XCTAssertTrue(PlayerFailure.offline("No connection").isAbsence)
        XCTAssertNil(PlayerFailure(admission: PlaybackTransportError.staleAuthority, detail: nil), "superseded is no failure")
        XCTAssertNil(PlayerFailure(admission: CancellationError(), detail: nil))
        XCTAssertEqual(PlayerFailure.accessRefused.message, "Sign-in expired or access was refused. Retry playback, or sign in again.")
        XCTAssertEqual(PlayerFailure.notAllowed.message,
                       "This account may not play films. An administrator of this server can allow it.")
        XCTAssertEqual(PlayerFailure.missingFile.message,
                       "The media file is missing on the server. Retry after the library is available, change server, or sign out.")
        XCTAssertEqual(PlayerFailure.network.message, "Network unavailable while preparing playback.")
        XCTAssertTrue(PlayerFailure.network.retries)
        XCTAssertFalse(PlayerFailure.missingFile.retries)
        XCTAssertFalse(PlayerFailure.notAllowed.retries, "it would be refused again")
        XCTAssertFalse(PlayerFailure.unplayable(detail: nil).retries)
    }

    func testStopsMapToTheirCopyAndAParkedItemIsNoFailure() {
        XCTAssertNil(PlayerFailure(stop: .parked, positionSeconds: 10, detail: nil))
        XCTAssertEqual(PlayerFailure(stop: .streamFailed, positionSeconds: 3_725, detail: nil), .streamLost(positionSeconds: 3_725))
        XCTAssertEqual(PlayerFailure.streamLost(positionSeconds: 3_725).message, "Playback stopped. Retry to continue from 1:02:05.")
        XCTAssertEqual(PlayerFailure(stop: .grantLapsed, positionSeconds: nil, detail: nil), .accessLapsed)
        XCTAssertEqual(PlayerFailure(stop: .proxyIsolation, positionSeconds: nil, detail: nil), .proxyIsolation)
        XCTAssertEqual(PlayerFailure(stop: .unplayable(engine: .primary), positionSeconds: nil, detail: "MP4, hevc"),
                       .unplayable(detail: "MP4, hevc"))
        XCTAssertEqual(PlayerFailure(stop: .refused("No", again: false), positionSeconds: nil, detail: "MP4, hevc"), .refused("No"))
        let ended = PlayerFailure(stop: .refused("No", again: true), positionSeconds: 10, detail: "MP4, hevc")
        XCTAssertEqual(ended?.message, "No")
        XCTAssertEqual(ended?.retries, true)
        XCTAssertEqual(PlayerClock.label(65), "1:05")
        XCTAssertEqual(PlayerClock.label(-3), "0:00")
    }
}

private extension LaunchGate {
    var blockedCopy: String? {
        if case .blocked(_, let copy) = self { return copy.en }
        return nil
    }
}
