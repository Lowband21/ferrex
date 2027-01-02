import Foundation
import FerrexConnectFfi
import FerrexPresentationCore
import UIKit
import XCTest
@testable import FerrexClient
@testable import FerrexFoundation

/// The pause between what has played and what comes: who starts what, what is held and what is forgotten. The player,
/// Rust's play intent and the queue are the real ones, over a scripted owner.
@MainActor
final class PlayerCutTests: XCTestCase {
    // MARK: Autoplay

    func testTheNextEpisodeOpensByItselfAndTheWayBackShowsForAMoment() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        cut.pace.patience = .seconds(30)
        XCTAssertTrue(cut.canStopHere)
        XCTAssertFalse(cut.canGoBack)
        try await harness.watch(0...28)
        let revision = player.changes.revision
        try await harness.end()
        XCTAssertEqual(cut.stage, .opening)
        XCTAssertNil(player.partySource, "nothing that a room could take over")
        XCTAssertFalse(player.canChangePlayback)
        XCTAssertFalse(player.canUseStory)
        try await playerEventually { harness.owner.plays.count == 2 }
        let next = try XCTUnwrap(harness.owner.plays.last)
        XCTAssertEqual(next.logical.uuidString.lowercased(), CutShow.fourth.id)
        XCTAssertEqual(next.file.uuidString.lowercased(), CutShow.fourth.file?.id)
        XCTAssertEqual(next.startMS, 0, "a place saved in it belongs to its own page")
        XCTAssertFalse(next.startPaused)
        XCTAssertTrue(harness.server.requests.isEmpty)
        XCTAssertEqual(harness.layers.started, [PlayerHarness.caller], "the page never closed")
        XCTAssertTrue(harness.layers.ended.isEmpty)
        try await playerEventually("the page of the series reads again") { player.changes.revision > revision }

        cut.pace.offer = .milliseconds(150)
        harness.begin()
        try await playerEventually { cut.stage == nil }
        XCTAssertTrue(cut.offering)
        XCTAssertTrue(player.canChangePlayback)
        try await playerEventually { !cut.offering }
        XCTAssertTrue(cut.canGoBack, "it stays in the controls")
        XCTAssertFalse(cut.moments.isEmpty)
        XCTAssertEqual(player.episodes?.index, 1)
        XCTAssertEqual(harness.owner.plays.count, 2)
    }

    func testStayingStopsASlowStartAndPlayBeginsItAgain() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually { cut.stage == .waiting && harness.owner.plays.count == 2 }
        let stops = harness.owner.stops
        cut.stay()
        XCTAssertEqual(cut.stage, .between)
        XCTAssertEqual(harness.owner.stops, stops + 1, "what was on its way does not come")
        XCTAssertEqual(player.status, .idle)
        XCTAssertTrue(player.presented)
        harness.owner.phase = .playing // a late answer
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(cut.stage, .between)
        harness.owner.phase = .idle

        cut.goOn()
        XCTAssertEqual(cut.stage, .waiting, "who asked sees at once that something happens")
        try await playerEventually { harness.owner.plays.count == 3 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 0)
        harness.begin()
        try await playerEventually { cut.stage == nil }
        XCTAssertFalse(cut.offering, "the viewer has just been there")
        XCTAssertTrue(cut.canGoBack)
    }

    func testWithoutAutoplayThePageWaitsForAChoice() async throws {
        let harness = try await PlayerHarness.playing(autoplay: false)
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        XCTAssertFalse(cut.canStopHere, "there is nothing to stop")
        try await harness.watch(0...28)
        cut.pace.episode = .milliseconds(200)
        try await harness.end()
        XCTAssertEqual(cut.stage, .dark, "a breath after the last credit")
        try await playerEventually { cut.stage == .between }
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(cut.stage, .between)
        XCTAssertEqual(harness.owner.plays.count, 1)
        let next = try XCTUnwrap(cut.onward?.episode)
        XCTAssertEqual(next.name(beside: cut.ending?.episode), "episode 4")
        XCTAssertEqual(next.card(after: cut.ending?.episode), ["Episode 4"])
        XCTAssertEqual(Mirror(reflecting: next).children.compactMap(\.label), ["season", "number"], "all that this page gets of it")
        XCTAssertNil(cut.onward?.positionMS)
        XCTAssertTrue(cut.showsEnding)
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 2 }
    }

    func testATapOnTheDarkShowsThePageAtOnce() async throws {
        let manual = try await PlayerHarness.playing(autoplay: false)
        defer { manual.controller.close() }
        manual.controller.cut.pace.episode = .seconds(30)
        try await manual.end()
        manual.controller.cut.wake()
        XCTAssertEqual(manual.controller.cut.stage, .between)

        let opening = try await PlayerHarness.playing()
        defer { opening.controller.close() }
        opening.controller.cut.pace.patience = .seconds(30)
        try await opening.end()
        try await playerEventually { opening.owner.plays.count == 2 }
        opening.controller.cut.wake()
        XCTAssertEqual(opening.controller.cut.stage, .between, "and nothing plays before the viewer says so")
        XCTAssertEqual(opening.controller.status, .idle)
    }

    func testStoppingAfterThisEpisodeCountsOnce() async throws {
        let harness = try await PlayerHarness.playing([CutShow.third, CutShow.fourth, CutShow.nextSeason])
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        cut.toggleStop()
        XCTAssertTrue(cut.stopsHere)
        try await harness.end()
        try await playerEventually { cut.stage == .between }
        XCTAssertEqual(harness.owner.plays.count, 1)
        XCTAssertFalse(cut.stopsHere)
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 2 }
        harness.begin()
        try await playerEventually { cut.stage == nil && cut.canStopHere }
        try await harness.end()
        try await playerEventually("the one after it opens by itself again") { harness.owner.plays.count == 3 }

        // Another episode, chosen by hand, does not inherit it.
        let other = try await PlayerHarness.playing()
        defer { other.controller.close() }
        other.controller.cut.toggleStop()
        other.controller.jump(to: 1, generation: other.controller.playbackGeneration)
        XCTAssertFalse(other.controller.cut.stopsHere)
    }

    func testOnlyTheViewerGoesOnPastAStopInTheirOrder() async throws {
        let order = [CutShow.third.id, CutShow.fourth.id]
        let harness = try await PlayerHarness.playing { owner in
            owner.episodeSequence = order
            owner.episodeStops = [CutShow.third.id]
        }
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        XCTAssertFalse(cut.canStopHere, "it stops here anyway")
        try await harness.end()
        try await playerEventually { cut.stage == .between }
        XCTAssertEqual(harness.owner.plays.count, 1)
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 2 }
    }

    func testAFileThatHoldsTwoEpisodesIsFollowedByAnotherFile() async throws {
        var twin = CutShow.fourth
        twin.file = CutShow.third.file
        let fifth = CutShow.episode(1, 5, "The one after both", id: 4)
        let harness = try await PlayerHarness.playing([CutShow.third, twin, fifth])
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        XCTAssertEqual(harness.owner.plays.last?.logical.uuidString.lowercased(), fifth.id, "both have just been seen")
        XCTAssertEqual(cut.onward?.episode.number, 5)

        let last = try await PlayerHarness.playing([CutShow.third, twin])
        defer { last.controller.close() }
        XCTAssertFalse(last.controller.cut.canStopHere)
        try await last.end()
        try await playerEventually { last.controller.cut.stage == .rest }
        XCTAssertEqual(last.owner.plays.count, 1)
    }

    func testAMissingEpisodeIsNotPassedOverByItself() async throws {
        let fifth = CutShow.episode(1, 5, "Two later", id: 4)
        let gap = try await PlayerHarness.playing([CutShow.third, fifth])
        defer { gap.controller.close() }
        XCTAssertFalse(gap.controller.cut.canStopHere)
        try await gap.end()
        try await playerEventually { gap.controller.cut.stage == .between }
        XCTAssertEqual(gap.owner.plays.count, 1)
        XCTAssertEqual(gap.controller.cut.onward?.episode.number, 5, "the viewer sees which one it is, and may go on")

        // In an order of its own the server has said itself where to stop.
        let order = [CutShow.third.id, fifth.id]
        let ordered = try await PlayerHarness.playing([CutShow.third, fifth]) { $0.episodeSequence = order }
        defer { ordered.controller.close() }
        try await ordered.end()
        try await playerEventually { ordered.owner.plays.count == 2 }
    }

    func testStoppingHoldsWhileTheSameEpisodeGoesOn() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...12)
        cut.toggleStop()
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.streamFailed)
        try await playerEventually { player.canRetry }
        XCTAssertEqual(cut.watch?.isLooking, false, "nothing plays that could be looked at")
        player.retry()
        try await playerEventually { harness.owner.plays.count == 2 }
        harness.begin(at: 12)
        try await playerEventually { player.status == .playing && cut.watch?.isLooking == true && cut.canStopHere }
        XCTAssertTrue(cut.stopsHere, "it is still the episode they meant")
        try await harness.watch(12...28)
        try await harness.end()
        try await playerEventually { cut.stage == .between }
        XCTAssertEqual(harness.owner.plays.count, 2)
        XCTAssertTrue(cut.moments.contains { $0.positionMS < 10_000 }, "what was seen before the error counts as well")
    }

    func testNothingOpensBehindAnotherApp() async throws {
        let away = try await PlayerHarness.playing()
        defer { away.controller.close() }
        away.controller.cut.hidden = true
        try await away.end()
        try await playerEventually { away.controller.cut.stage == .between }
        XCTAssertEqual(away.owner.plays.count, 1)
        away.controller.cut.hidden = false
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertEqual(away.controller.cut.stage, .between, "coming back is no choice")

        // Nor is it when the order is only read once the viewer is there again.
        let records = SlowRecords()
        let late = try await PlayerHarness.playing(records: records)
        defer { late.controller.close() }
        try await late.watch(0...29)
        late.controller.cut.hidden = true
        try late.finish()
        try await playerEventually { late.controller.cut.stage == .unknown(checking: true) }
        late.controller.cut.hidden = false
        records.answer(CutShow.load([CutShow.third, CutShow.fourth]))
        try await playerEventually { late.controller.cut.stage == .between }
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertEqual(late.owner.plays.count, 1)

        let leaves = try await PlayerHarness.playing()
        defer { leaves.controller.close() }
        leaves.controller.cut.pace.patience = .seconds(30)
        try await leaves.end()
        try await playerEventually { leaves.owner.plays.count == 2 }
        leaves.controller.cut.hidden = true
        XCTAssertEqual(leaves.controller.cut.stage, .between)
        XCTAssertEqual(leaves.controller.status, .idle)
    }

    func testAFilmThatBreaksOffDoesNotStartAnotherAndSkippingTheCreditsDoes() async throws {
        let harness = try await PlayerHarness.playing()
        defer { harness.controller.close() }
        try await harness.watch(0...12, of: 3_000)
        try harness.finish()
        try await playerEventually { harness.controller.cut.stage == .between }
        XCTAssertEqual(harness.owner.plays.count, 1)

        let marker = EpisodeMarker(kind: "ending", startMs: 10_000, endMs: 2_998_000)
        let skips = try await PlayerHarness.playing { $0.episodeMarkers = [marker] }
        let player = skips.controller
        defer { player.close() }
        try await skips.watch(0...12, of: 3_000)
        XCTAssertEqual(player.currentMarker, marker)
        player.skip(marker, generation: player.playbackGeneration)
        XCTAssertEqual(skips.owner.seeks, [2_998])
        // For a moment it still says where it was.
        try await skips.watch(13...14, of: 3_000)
        try skips.finish()
        try await playerEventually { skips.owner.plays.count == 2 }
    }

    // MARK: Back, and on from the same picture

    func testTheNextEpisodeWaitsAtItsPictureAndGoesOnFromThere() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        try await harness.watch(0...4)
        XCTAssertTrue(cut.canGoBack)
        let pauses = harness.owner.pauses, resumes = harness.owner.resumes, stops = harness.owner.stops
        cut.back()
        XCTAssertEqual(cut.stage, .between)
        XCTAssertEqual(cut.onward?.place, .held(positionMS: 4_000))
        XCTAssertEqual(harness.owner.pauses, pauses + 1)
        XCTAssertTrue(cut.showsHeld, "its own surface, not a copy")
        XCTAssertEqual(cut.onward?.aspect ?? 0, 16.0 / 9, accuracy: 0.01)
        harness.pause()
        try await playerEventually { player.status == .paused && cut.onward?.legible == true && cut.onward?.still != nil }
        XCTAssertEqual(cut.stage, .between, "paused is where it should be")
        XCTAssertFalse(player.canChangePlayback)
        XCTAssertNil(player.partySource)

        cut.goOn()
        XCTAssertNil(cut.stage)
        XCTAssertEqual(harness.owner.resumes, resumes + 1)
        XCTAssertEqual(harness.owner.stops, stops, "the same item")
        XCTAssertEqual(harness.owner.plays.count, 2)
        XCTAssertTrue(harness.owner.seeks.isEmpty)
        harness.owner.phase = .playing
        try await playerEventually { player.status == .playing }
        XCTAssertTrue(cut.canGoBack, "as often as they like")
        XCTAssertFalse(cut.offering)
    }

    func testGoingBackDuringAJumpKeepsThePlaceItGoesTo() async throws {
        let harness = try await PlayerHarness.playing()
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        try await harness.watch(0...3)
        harness.owner.screen = nil
        harness.owner.jump = 25
        cut.back()
        XCTAssertEqual(cut.onward?.place, .held(positionMS: 25_000))
    }

    func testAHeadsetOrTheLockScreenAlsoGoesOn() async throws {
        let harness = try await PlayerHarness.playing()
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        cut.back()
        harness.pause()
        try await playerEventually { harness.controller.status == .paused }
        cut.replay()
        let excerpt = try XCTUnwrap(harness.owner.excerpts.last)
        harness.owner.phase = .playing
        try await playerEventually { cut.stage == nil }
        XCTAssertNil(cut.excerpt)
        XCTAssertEqual(excerpt.phase, .ended, "two films never sound at once")
    }

    func testANewSeasonHasBothNumbersAndADarkPictureIsNotShown() async throws {
        let harness = try await PlayerHarness.playing([CutShow.third, CutShow.nextSeason])
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        harness.owner.screen = { _ in CutShow.frame(at: 0, dark: true) }
        cut.back()
        try await playerEventually { cut.onward?.legible == false }
        XCTAssertFalse(cut.showsHeld, "half a page of black looks broken")
        let next = try XCTUnwrap(cut.onward?.episode)
        XCTAssertEqual(next.card(after: cut.ending?.episode), ["Season 2", "Episode 1"])
        XCTAssertEqual(next.name(beside: cut.ending?.episode), "S2 E1")
        XCTAssertEqual(next.short, "S2 E1")

        // The decoder has no picture that could be shown: Dolby Vision, or the way to another place.
        cut.goOn()
        harness.owner.screen = nil
        harness.owner.position = PlaybackPosition(seconds: 7, duration: 3_000, playing: true)
        cut.back()
        XCTAssertEqual(cut.onward?.place, .held(positionMS: 7_000))
        XCTAssertFalse(cut.showsHeld)
        XCTAssertNil(cut.onward?.still)
    }

    func testAnEpisodeThatIsLostWhileItWaitsKeepsItsPlace() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        try await harness.watch(0...9)
        cut.back()
        harness.pause()
        try await playerEventually { player.status == .paused && cut.onward?.still != nil }
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.grantLapsed)
        try await playerEventually { cut.onward?.place == .left(positionMS: 9_000) }
        XCTAssertEqual(cut.stage, .between, "no error for something that nobody watches")
        XCTAssertEqual(player.status, .idle)
        XCTAssertTrue(player.presented)
        XCTAssertFalse(cut.showsHeld)
        XCTAssertNotNil(cut.onward?.still, "its picture stands in for it")
        XCTAssertFalse(cut.moments.isEmpty)
        cut.goOn()
        XCTAssertEqual(cut.stage, .waiting)
        try await playerEventually { harness.owner.plays.count == 3 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 9_000)
        XCTAssertEqual(harness.owner.plays.last?.logical.uuidString.lowercased(), CutShow.fourth.id)
    }

    func testAnEpisodeThatIsPutAsideWhileItWaitsIsLoadedAgainInPlace() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        try await harness.watch(0...5)
        cut.back()
        harness.pause()
        try await playerEventually { player.status == .paused && cut.onward?.still != nil }
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.parked)
        try await Task.sleep(for: .milliseconds(60))
        XCTAssertEqual(cut.onward?.place, .held(positionMS: 5_000))
        XCTAssertFalse(cut.showsHeld)
        let resumes = harness.owner.resumes
        cut.goOn()
        XCTAssertEqual(cut.stage, .waiting)
        XCTAssertEqual(harness.owner.resumes, resumes + 1, "the owner knows where it was")
        XCTAssertEqual(harness.owner.plays.count, 2)
        cut.stay()
        XCTAssertEqual(cut.onward?.place, .left(positionMS: 5_000))
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 3 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 5_000)
    }

    // MARK: Looking back

    func testAReplayTouchesNeitherTheEpisodeThatWaitsNorItsProgress() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        let first = try XCTUnwrap(harness.owner.plays.first)
        try await harness.goToNext()
        cut.back()
        harness.pause()
        try await playerEventually { player.status == .paused }
        let ending = try XCTUnwrap(cut.moment)
        XCTAssertTrue(cut.showsEnding)
        XCTAssertGreaterThan(ending.positionMS, 19_000)
        XCTAssertLessThanOrEqual(ending.positionMS + ending.lengthMS, 30_000)
        XCTAssertEqual(CutShow.shot(in: try XCTUnwrap(cut.picture(of: ending))), CutShow.shot(at: ending.positionMS))
        let before = (harness.owner.plays.count, harness.owner.pauses, harness.owner.resumes, harness.owner.stops, player.changes.revision)

        cut.replay()
        let excerpt = try XCTUnwrap(harness.owner.excerpts.last)
        XCTAssertTrue(cut.excerpt === excerpt)
        XCTAssertEqual(excerpt.file, first.file, "the episode that is over")
        XCTAssertEqual(excerpt.fromMS, ending.positionMS)
        XCTAssertEqual(excerpt.lengthMS, ending.lengthMS)
        XCTAssertEqual(WatchedReel.excerptMS, NativeExcerpt.longestMS, "the owner refuses more")
        cut.replay()
        XCTAssertEqual(harness.owner.excerpts.count, 1, "one at a time")
        cut.step(-1)
        XCTAssertTrue(cut.showsEnding, "the page behind it stays as it was")
        excerpt.phase = .playing
        cut.excerpt?.toggle()
        XCTAssertEqual(excerpt.phase, .paused)
        cut.excerpt?.toggle()
        XCTAssertEqual(excerpt.phase, .playing)
        try await Task.sleep(for: .milliseconds(40))
        excerpt.phase = .ended
        try await playerEventually { cut.excerpt == nil }
        XCTAssertEqual(cut.stage, .between)
        XCTAssertNil(cut.notice)

        cut.replay()
        cut.endExcerpt()
        XCTAssertNil(cut.excerpt)
        XCTAssertEqual(harness.owner.excerpts.last?.stops, 1)
        let after = (harness.owner.plays.count, harness.owner.pauses, harness.owner.resumes, harness.owner.stops, player.changes.revision)
        XCTAssertTrue(before == after, "\(before) \(after)")
        XCTAssertTrue(harness.owner.seeks.isEmpty)
        XCTAssertTrue(cut.showsHeld)
        XCTAssertEqual(cut.onward?.positionMS, 0)

        cut.replay()
        cut.goOn()
        XCTAssertNil(cut.excerpt)
        XCTAssertEqual(harness.owner.excerpts.last?.phase, .ended)
    }

    func testAReplayThatCannotPlaySaysSoAndLeavesTheChoice() async throws {
        let harness = try await PlayerHarness.playing(autoplay: false)
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually { cut.stage == .between }
        cut.replay()
        harness.owner.excerpts.last?.phase = .failed
        try await playerEventually { cut.excerpt == nil && cut.notice != nil }
        XCTAssertEqual(cut.stage, .between)
        cut.step(-1)
        XCTAssertNil(cut.notice)
        harness.owner.excerptError = PlaybackTransportError.staleAuthority
        cut.replay()
        XCTAssertNil(cut.excerpt)
        XCTAssertNotNil(cut.notice)
        cut.goOn()
        XCTAssertNil(cut.notice)
        try await playerEventually { harness.owner.plays.count == 2 }
    }

    func testEarlierMomentsAreOneStepAwayAndStopWhatOpens() async throws {
        let harness = try await PlayerHarness.playing()
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually { cut.stage == .waiting }
        let count = cut.moments.count
        XCTAssertGreaterThan(count, 1)
        XCTAssertNotNil(cut.earlier)
        cut.step(-1)
        XCTAssertEqual(cut.stage, .between, "who looks around does not want to be interrupted")
        XCTAssertTrue(cut.turnedBack)
        XCTAssertFalse(cut.showsEnding)
        XCTAssertEqual(cut.selection, count - 2)
        cut.step(-count)
        XCTAssertEqual(cut.selection, count - 2)
        cut.step(1)
        cut.step(1)
        XCTAssertTrue(cut.showsEnding)
        for (one, next) in zip(cut.moments, cut.moments.dropFirst()) { XCTAssertLessThan(one.positionMS, next.positionMS) }
    }

    // MARK: Where nothing follows

    func testAFilmRestsAndCanBeLookedBackAtAndPlayedAgain() async throws {
        let harness = PlayerHarness()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        harness.owner.screen = { CutShow.frame(at: $0) }
        var request = PlayerHarness.request(start: .at(seconds: 5))
        request.subject.kind = .movie
        player.play(request)
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.begin(at: 5)
        try await playerEventually { player.status == .playing }
        try await harness.watch(5...28)
        XCTAssertFalse(cut.canStopHere)
        cut.pace.film = .milliseconds(300)
        try await harness.end()
        XCTAssertEqual(cut.stage, .dark)
        try await playerEventually { cut.stage == .rest }
        XCTAssertNil(cut.onward)
        XCTAssertNil(cut.ending?.episode)
        cut.lookBack()
        XCTAssertEqual(cut.stage, .print)
        XCTAssertTrue(cut.showsEnding)
        cut.replay()
        XCTAssertNotNil(cut.excerpt)
        XCTAssertEqual(harness.owner.plays.count, 1)
        cut.playAgain()
        XCTAssertNil(cut.stage)
        XCTAssertNil(cut.excerpt)
        XCTAssertNil(cut.ending)
        try await playerEventually { harness.owner.plays.count == 2 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 0)
        XCTAssertEqual(harness.owner.plays.last?.logical, harness.owner.plays.first?.logical)
        XCTAssertEqual(harness.layers.started.count, 1)
    }

    func testTheLastEpisodeHereIsOnlyAFinaleIfTheSeriesIsOver() async throws {
        let last = CutShow.episode(1, 3, "In Perpetuity", id: 1, aired: "2024-05-01")
        func show(_ status: String?, inProduction: Bool = false, aired: String? = "2024-05-01") -> DetailSeries {
            var show = DetailSeries(id: CutShow.series, library: CorpusSession.shows, title: "Severance")
            show.status = status
            show.inProduction = inProduction
            show.lastAirDate = aired
            return show
        }
        func season(_ count: Int?) -> [DetailSeason] {
            [DetailSeason(id: LibraryFixtures.id(0x301), number: 1, title: "Season 1", episodeCount: count)]
        }
        let cases: [(String, DetailSeries, [DetailSeason], Bool)] = [
            ("it is over", show("Ended"), season(3), true),
            ("it goes on", show("Returning Series"), season(3), false),
            ("nobody knows", show(nil), season(3), false),
            ("more is made", show("Ended", inProduction: true), season(3), false),
            ("something aired later", show("Ended", aired: "2025-01-01"), season(3), false),
            ("nobody knows when", show("Ended", aired: nil), season(3), false),
            ("the season has more", show("Ended"), season(9), false),
            ("nobody knows how many", show("Ended"), season(nil), false),
            ("no such season", show("Ended"), [], false),
        ]
        for (name, show, seasons, finale) in cases {
            let harness = try await PlayerHarness.playing([last], show: show, seasons: seasons)
            let cut = harness.controller.cut
            XCTAssertNil(harness.controller.episodes, "one episode is no choice")
            XCTAssertFalse(cut.canStopHere)
            try await harness.end()
            try await playerEventually(name) { cut.stage == .rest }
            XCTAssertEqual(cut.ending?.standing, finale ? .finale : .caughtUp, name)
            XCTAssertEqual(cut.ending?.series, "Severance")
            XCTAssertEqual(cut.ending?.episode?.short, "S1 E3")
            XCTAssertNil(cut.onward, name)
            harness.controller.close()
        }
    }

    func testAnEpisodeThatStandsInNoOrderRestsWithoutAnErrorOrAClaim() async throws {
        let special = CutShow.episode(0, 3, "A special", id: 1)
        let others = [CutShow.fourth.id]
        let cases: [(String, [DetailEpisode], [String]?, String)] = [
            ("a special", [special, CutShow.fourth], nil, "Special 3"),
            ("one that the viewer's order leaves out", [CutShow.third, CutShow.fourth], others, "S1 E3"),
            ("an order of nothing", [CutShow.third, CutShow.fourth], [], "S1 E3"),
        ]
        for (name, episodes, order, place) in cases {
            let harness = try await PlayerHarness.playing(episodes) { $0.episodeSequence = order }
            let cut = harness.controller.cut
            try await harness.watch(0...28)
            try await harness.end()
            try await playerEventually(name) { cut.stage == .rest }
            XCTAssertNil(cut.ending?.standing, "\(name): it is neither the last one nor caught up")
            XCTAssertEqual(cut.ending?.episode?.short, place, name)
            XCTAssertEqual(cut.ending?.series, "Severance", name)
            XCTAssertNil(cut.onward, name)
            cut.lookBack()
            XCTAssertEqual(cut.stage, .print, name)
            harness.controller.close()
        }

        // One that came from a room, without its series.
        let harness = PlayerHarness(records: FakeDetailRecords([.failed(message: "nobody should ask")]))
        defer { harness.controller.close() }
        harness.controller.play(PlayerHarness.request(start: .fromBeginning))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.begin()
        try await playerEventually { harness.controller.status == .playing }
        try await harness.end()
        try await playerEventually { harness.controller.cut.stage == .rest }
        XCTAssertNil(harness.controller.cut.ending?.episode)
        XCTAssertNil(harness.controller.cut.ending?.standing)
    }

    func testAnOrderThatCannotBeReadIsNoEndAndItsRetryWaitsForAChoice() async throws {
        let records = FakeDetailRecords([.failed(message: "offline")])
        let harness = try await PlayerHarness.playing(records: records)
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        XCTAssertFalse(cut.canStopHere)
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually { cut.stage == .unknown(checking: false) }
        XCTAssertNil(cut.ending?.standing)
        XCTAssertNil(cut.ending?.episode, "not even its number is made up")
        cut.lookBack()
        XCTAssertEqual(cut.stage, .unknown(checking: false))
        cut.retry()
        XCTAssertEqual(cut.stage, .unknown(checking: true))
        try await playerEventually { cut.stage == .unknown(checking: false) }

        records.loads = [CutShow.load([CutShow.third, CutShow.fourth])]
        XCTAssertTrue(player.autoplays)
        cut.retry()
        try await playerEventually { cut.stage == .between }
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(cut.stage, .between, "the answer waits for the viewer")
        XCTAssertEqual(harness.owner.plays.count, 1)
        XCTAssertEqual(cut.onward?.episode.number, 4)
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 2 }

        // The answer can also be that nothing follows.
        let last = FakeDetailRecords([.failed(message: "offline")])
        let end = try await PlayerHarness.playing(records: last)
        defer { end.controller.close() }
        try await end.end()
        try await playerEventually { end.controller.cut.stage == .unknown(checking: false) }
        last.loads = [CutShow.load([CutShow.third])]
        end.controller.cut.retry()
        try await playerEventually { end.controller.cut.stage == .rest }
    }

    func testAnOrderThatCannotBeReadIsReadAgainOnceTheServerIsBack() async throws {
        let records = FakeDetailRecords([.failed(message: "offline")])
        let harness = try await PlayerHarness.playing(records: records)
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually { cut.stage == .unknown(checking: false) }
        records.loads = [CutShow.load([CutShow.third, CutShow.fourth])]

        // Nobody expects that hours later any more.
        player.patience = .init(pauses: [.milliseconds(20)], limit: .zero)
        cut.restored()
        XCTAssertEqual(cut.stage, .unknown(checking: false))

        player.patience = .init(pauses: [.milliseconds(20)], limit: .seconds(30))
        cut.restored()
        try await playerEventually("it goes on by itself, as at the end") { harness.owner.plays.count == 2 }
        XCTAssertEqual(harness.owner.plays.last?.logical.uuidString.lowercased(), CutShow.fourth.id)
        cut.restored()
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(harness.owner.plays.count, 2)
    }

    func testAnOrderThatIsStillReadAtTheEndCanStillAutoplay() async throws {
        let records = SlowRecords()
        let harness = try await PlayerHarness.playing(records: records)
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually { cut.stage == .unknown(checking: true) }
        cut.pace.patience = .seconds(30)
        cut.pace.episode = .seconds(30)
        records.answer(CutShow.load([CutShow.third, CutShow.fourth]))
        try await playerEventually { harness.owner.plays.count == 2 }
        XCTAssertEqual(cut.stage, .waiting, "a page that is there does not go dark again")

        // Without autoplay it shows the choice at once.
        let slow = SlowRecords()
        let manual = try await PlayerHarness.playing(records: slow, autoplay: false)
        defer { manual.controller.close() }
        try await manual.end()
        try await playerEventually { manual.controller.cut.stage == .unknown(checking: true) }
        manual.controller.cut.pace.episode = .seconds(30)
        slow.answer(CutShow.load([CutShow.third, CutShow.fourth]))
        try await playerEventually { manual.controller.cut.stage == .between }
        XCTAssertEqual(manual.owner.plays.count, 1)

        // Closing the page also ends the question.
        let late = SlowRecords()
        let closed = try await PlayerHarness.playing(records: late)
        try await closed.end()
        try await playerEventually { closed.controller.cut.stage == .unknown(checking: true) }
        closed.controller.close()
        late.answer(CutShow.load([CutShow.third, CutShow.fourth]))
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertNil(closed.controller.cut.stage)
        XCTAssertEqual(closed.owner.plays.count, 1)
        XCTAssertFalse(closed.controller.presented)
    }

    // MARK: Who else has a say

    func testDoneClosesThePlayerLikeItsOwnButton() async throws {
        for stay in [false, true] {
            let harness = try await PlayerHarness.playing()
            let player = harness.controller
            try await harness.watch(0...28)
            try await harness.end()
            try await playerEventually { harness.owner.plays.count == 2 }
            if stay { player.cut.stay() }
            player.close()
            XCTAssertFalse(player.presented)
            XCTAssertEqual(player.status, .idle)
            XCTAssertEqual(harness.layers.ended, [1])
            XCTAssertNil(player.cut.stage)
            XCTAssertNil(player.cut.ending)
            XCTAssertTrue(player.cut.moments.isEmpty)
            XCTAssertFalse(harness.owner.watchesPictures)
        }
    }

    func testAnotherAccountOrNoneLeavesNothingBehind() async throws {
        for phase in [ShellSessionPhase.signedOut, .ready(PlayerHarness.scope(epoch: 2)), .ready(PlayerHarness.scope(account: LibraryFixtures.id(0xb0b)))] {
            let harness = try await PlayerHarness.playing(autoplay: false)
            let player = harness.controller
            try await harness.watch(0...28)
            try await harness.end()
            try await playerEventually { player.cut.stage == .between }
            player.cut.replay()
            XCTAssertNotNil(player.cut.excerpt)
            player.follow(phase)
            XCTAssertFalse(player.presented)
            XCTAssertNil(player.cut.stage)
            XCTAssertNil(player.cut.ending)
            XCTAssertNil(player.cut.onward)
            XCTAssertNil(player.cut.excerpt)
            XCTAssertEqual(harness.owner.excerpts.last?.phase, .ended)
            XCTAssertNil(player.cut.watch)
        }
    }

    func testAnEpisodeThatDoesNotOpenLeavesTheEndingAndAnotherTry() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        harness.owner.playError = PlaybackTransportError.ticketRefused(status: 404)
        try await harness.watch(0...29)
        try harness.finish()
        try await playerEventually { cut.trouble != nil }
        XCTAssertEqual(cut.trouble, PlayerFailure.missingFile.message)
        XCTAssertEqual(cut.stage, .between)
        XCTAssertEqual(player.status, .idle)
        XCTAssertTrue(player.presented)
        XCTAssertTrue(harness.layers.ended.isEmpty)
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(harness.owner.plays.count, 2, "it does not try again by itself")
        cut.replay()
        XCTAssertNotNil(cut.excerpt, "the ending is still there")
        cut.endExcerpt()

        // Nor does a try by hand that fails take it away.
        cut.goOn()
        XCTAssertNil(cut.trouble)
        try await playerEventually { cut.trouble != nil }
        XCTAssertEqual(harness.owner.plays.count, 3)
        harness.owner.playError = nil
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 4 }
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.streamFailed)
        try await playerEventually("it was admitted and broke off before it played") { cut.trouble != nil }
        XCTAssertEqual(cut.stage, .between)
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 5 }
        harness.begin()
        try await playerEventually { cut.stage == nil }
        XCTAssertTrue(cut.canGoBack)
        XCTAssertNil(cut.trouble)

        // Once it has played its errors are those of any film, and Retry goes on from there.
        try await harness.watch(0...7)
        harness.owner.position = nil
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.streamFailed)
        try await playerEventually { player.canRetry }
        XCTAssertNil(cut.stage)
        XCTAssertNil(cut.ending)
    }

    // MARK: A server that restarts

    func testTheNextEpisodeWaitsForAServerThatIsAway() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        player.patience = .init(pauses: [.milliseconds(20)], limit: .seconds(30))
        harness.owner.playError = PlaybackTransportError.ticketUnavailable
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually("it asks again by itself") { harness.owner.plays.count >= 4 }
        XCTAssertTrue(player.awaitsServer)
        XCTAssertGreaterThanOrEqual(harness.owner.looks, 2)
        XCTAssertNil(cut.trouble)
        try await playerEventually("whoever looks at it sees that it loads") { cut.stage == .waiting }

        // The app has noticed it by now, so Rust lets nothing start.
        harness.readiness.readiness = FakePlayerReadiness.offline
        try await Task.sleep(for: .milliseconds(60))
        // No attempt is on its way any more, which could still succeed.
        harness.owner.playError = nil
        let asked = harness.owner.plays.count, looks = harness.owner.looks
        try await playerEventually("it goes on looking for the server") { harness.owner.looks >= looks + 2 }
        XCTAssertEqual(harness.owner.plays.count, asked)
        XCTAssertTrue(player.awaitsServer)
        XCTAssertNil(cut.trouble)

        harness.readiness.readiness = FakePlayerReadiness.online
        try await playerEventually("it starts once the server is back") {
            harness.owner.plays.count == asked + 1 && !player.awaitsServer
        }
        let next = try XCTUnwrap(harness.owner.plays.last)
        XCTAssertEqual(next.logical.uuidString.lowercased(), CutShow.fourth.id)
        XCTAssertEqual(next.startMS, 0)
        XCTAssertEqual(harness.layers.started, [PlayerHarness.caller], "the page never closed")
        harness.begin()
        try await playerEventually { cut.stage == nil }
        XCTAssertTrue(cut.canGoBack, "the ending is still there")
        XCTAssertEqual(player.episodes?.index, 1)
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(harness.owner.plays.count, asked + 1)
    }

    func testAnEpisodeDoesNotWaitForEverNorForAViewerWhoStays() async throws {
        let late = try await PlayerHarness.playing()
        defer { late.controller.close() }
        late.controller.patience = .init(pauses: [.milliseconds(20)], limit: .milliseconds(150))
        late.owner.playError = PlaybackTransportError.ticketUnavailable
        try await late.end()
        try await playerEventually { late.controller.cut.trouble != nil }
        XCTAssertEqual(late.controller.cut.stage, .between)
        XCTAssertFalse(late.controller.awaitsServer)
        XCTAssertGreaterThan(late.owner.plays.count, 2)
        late.owner.playError = nil
        let count = late.owner.plays.count
        late.controller.cut.goOn()
        try await playerEventually { late.owner.plays.count == count + 1 }

        let stays = try await PlayerHarness.playing()
        defer { stays.controller.close() }
        stays.controller.patience = .init(pauses: [.milliseconds(20)], limit: .seconds(30))
        stays.owner.playError = PlaybackTransportError.ticketUnavailable
        try await stays.end()
        try await playerEventually { stays.controller.awaitsServer }
        stays.controller.cut.stay()
        XCTAssertFalse(stays.controller.awaitsServer)
        XCTAssertEqual(stays.controller.cut.stage, .between)
        let tries = stays.owner.plays.count
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(stays.owner.plays.count, tries)
        XCTAssertNil(stays.controller.cut.trouble)
    }

    func testWhatTheServerItselfDeclinesIsToldAtOnce() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        player.patience = .init(pauses: [.milliseconds(20)], limit: .seconds(30))
        harness.owner.playError = PlaybackTransportError.ticketRefused(status: 503)
        try await harness.end()
        try await playerEventually { cut.trouble != nil }
        XCTAssertFalse(player.awaitsServer)
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(harness.owner.plays.count, 2)
        XCTAssertEqual(harness.owner.looks, 0)
    }

    func testAnEpisodeChosenInTheControlsWaitsAsWell() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller
        defer { player.close() }
        player.patience = .init(pauses: [.milliseconds(20)], limit: .seconds(30))
        try await harness.watch(0...3)
        harness.readiness.readiness = FakePlayerReadiness.offline
        player.jump(to: 1, generation: player.playbackGeneration)
        XCTAssertTrue(player.awaitsServer)
        XCTAssertEqual(player.status, .loading)
        XCTAssertTrue(player.presented)
        try await playerEventually { harness.owner.looks >= 2 }
        XCTAssertEqual(harness.owner.plays.count, 1)
        harness.readiness.readiness = FakePlayerReadiness.online
        try await playerEventually { harness.owner.plays.count == 2 && !player.awaitsServer }
        XCTAssertEqual(harness.owner.plays.last?.logical.uuidString.lowercased(), CutShow.fourth.id)

        // Closing the player ends it too.
        harness.begin()
        try await playerEventually { player.status == .playing }
        harness.readiness.readiness = FakePlayerReadiness.offline
        player.jump(to: 0, generation: player.playbackGeneration)
        XCTAssertTrue(player.awaitsServer)
        player.close()
        XCTAssertFalse(player.awaitsServer)
        harness.readiness.readiness = FakePlayerReadiness.online
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(harness.owner.plays.count, 2)
    }

    func testTheNextEpisodeCanComeFromTheSourceThatTheServerOffers() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        let sentence = "The file on this server is not there. Uncle Bob has it in 720p."
        harness.owner.playError = PlaybackTransportError.unsupported(sentence)
        harness.owner.offer = SourceSample.bob
        try await harness.watch(0...29)
        try harness.finish()
        try await playerEventually { cut.trouble != nil }
        XCTAssertEqual(cut.trouble, sentence)
        XCTAssertEqual(player.offer, SourceSample.bob)
        harness.owner.playError = nil
        harness.owner.offer = nil
        player.playOffer()
        XCTAssertEqual(cut.stage, .waiting)
        try await playerEventually { harness.owner.plays.count == 3 }
        let next = try XCTUnwrap(harness.owner.plays.last)
        XCTAssertEqual(next.logical.uuidString.lowercased(), CutShow.fourth.id)
        XCTAssertEqual(next.source, SourceSample.bob.file)
        XCTAssertEqual(next.startMS, 0)
        harness.begin()
        try await playerEventually { cut.stage == nil }
        XCTAssertNil(player.offer)
        XCTAssertTrue(cut.canGoBack, "the ending is still there")
    }

    func testAnEpisodeThatCannotBeLoadedAgainKeepsItsPlace() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        try await harness.watch(0...6)
        cut.back()
        harness.pause()
        try await playerEventually { player.status == .paused }
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.parked)
        try await Task.sleep(for: .milliseconds(60))
        // Its session does not come back, and the owner has nothing to say about it.
        cut.goOn()
        XCTAssertEqual(cut.stage, .waiting)
        try await playerEventually("nobody waits forever") { cut.trouble != nil }
        XCTAssertEqual(cut.stage, .between)
        XCTAssertEqual(player.status, .idle)
        XCTAssertEqual(cut.onward?.place, .left(positionMS: 6_000))
        cut.goOn()
        try await playerEventually { harness.owner.plays.count == 3 }
        XCTAssertEqual(harness.owner.plays.last?.startMS, 6_000)
    }

    func testThePictureOfOnePauseNeverShowsInAnother() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        cut.back()
        let first = try XCTUnwrap(cut.onward?.pause)
        // Its picture is still being read when the viewer goes on and comes back, at the same millisecond.
        cut.goOn()
        XCTAssertNil(cut.onward?.pause)
        harness.owner.screen = nil
        cut.back()
        XCTAssertNotEqual(cut.onward?.pause, first)
        XCTAssertEqual(cut.onward?.legible, false)
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertNil(cut.onward?.still, "it belongs to the pause before")
        XCTAssertEqual(cut.onward?.legible, false)

        // Nor does one arrive after the item is gone.
        cut.goOn()
        harness.owner.screen = { CutShow.frame(at: $0) }
        cut.back()
        harness.owner.engine = nil
        harness.owner.phase = .stopped(.grantLapsed)
        try await playerEventually { cut.onward?.place == .left(positionMS: 0) }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(cut.stage, .between)
        XCTAssertNil(cut.onward?.still)
        XCTAssertNil(cut.onward?.legible)
    }

    func testAChoiceByHandForgetsWhatCameBefore() async throws {
        let harness = try await PlayerHarness.playing([CutShow.third, CutShow.fourth, CutShow.nextSeason])
        let player = harness.controller
        defer { player.close() }
        try await harness.watch(0...28)
        try await harness.goToNext()
        XCTAssertTrue(player.cut.canGoBack)
        player.jump(to: 2, generation: player.playbackGeneration)
        try await playerEventually { harness.owner.plays.count == 3 }
        harness.begin()
        try await playerEventually { player.status == .playing }
        XCTAssertFalse(player.cut.canGoBack, "nothing ended before this one")
        XCTAssertNil(player.cut.ending)
    }

    func testPicturesAreOnlyTakenOfWhatPlaysHereAndNotBehindOtherApps() async throws {
        let harness = try await PlayerHarness.playing()
        let player = harness.controller, cut = player.cut
        XCTAssertTrue(harness.owner.watchesPictures)
        var asked = 0
        harness.owner.screen = { asked += 1; return CutShow.frame(at: $0) }
        try await harness.watch(0...8)
        XCTAssertGreaterThan(asked, 3)
        harness.pause()
        try await playerEventually { player.status == .paused }
        try await Task.sleep(for: .milliseconds(40))
        var before = asked
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertEqual(asked, before, "nothing changes while it is paused")
        harness.owner.position?.playing = true
        harness.owner.phase = .playing
        try await playerEventually { cut.watch?.isLooking == true }
        try await harness.watch(9...12)
        XCTAssertGreaterThan(asked, before)
        cut.hidden = true
        try await Task.sleep(for: .milliseconds(40))
        before = asked
        try await harness.watch(13...14)
        XCTAssertEqual(asked, before)
        cut.hidden = false
        harness.owner.episodeMarkers = [EpisodeMarker(kind: "ending", startMs: 25_000, endMs: 29_500)]
        try await harness.watch(15...28)
        try await harness.end()
        XCTAssertGreaterThan(cut.moments.count, 1)
        XCTAssertTrue(cut.moments.allSatisfy { $0.positionMS < 25_000 }, "nobody comes back for the credits")
        for moment in cut.moments {
            XCTAssertEqual(CutShow.shot(in: try XCTUnwrap(cut.picture(of: moment))), CutShow.shot(at: moment.positionMS))
            XCTAssertEqual(moment.aspect, 16.0 / 9, accuracy: 0.01)
            XCTAssertLessThan(moment.picture.count, 400_000)
        }
        player.close()
        XCTAssertFalse(harness.owner.watchesPictures)
    }

    /// A place in one cut is another one in the next.
    func testPicturesOfTheFileBeforeAreForgotten() async throws {
        let harness = try await PlayerHarness.playing(autoplay: false)
        let cut = harness.controller.cut
        defer { harness.controller.close() }
        harness.owner.episodeMarkers = [EpisodeMarker(kind: "recap", startMs: 0, endMs: 29_000)]
        try await harness.watch(0...12)
        XCTAssertFalse(try XCTUnwrap(cut.watch).asides.isEmpty)
        harness.owner.otherFile = SourceSample.bob.file
        harness.owner.episodeMarkers = []
        try await harness.watch(13...28)
        XCTAssertTrue(try XCTUnwrap(cut.watch).asides.isEmpty)
        try await harness.end()
        XCTAssertFalse(cut.moments.isEmpty)
        XCTAssertTrue(cut.moments.allSatisfy { $0.positionMS >= 13_000 }, "\(cut.moments.map(\.positionMS))")
    }

    func testNothingOutlivesThePlayer() async throws {
        weak var player: PlayerController?
        weak var cut: PlayerCut?
        weak var watch: MomentWatch?
        weak var excerpt: FakeExcerpt?
        weak var film: NativePlayedFilm?
        do {
            var harness: PlayerHarness? = try await PlayerHarness.playing()
            player = harness?.controller
            cut = player?.cut
            try await harness?.watch(0...28)
            watch = cut?.watch
            XCTAssertNotNil(watch)
            try await harness?.end()
            try await playerEventually { cut?.stage == .waiting }
            film = cut?.ending?.film
            cut?.replay()
            excerpt = cut?.excerpt as? FakeExcerpt
            XCTAssertNotNil(film)
            XCTAssertNotNil(excerpt)
            player?.close()
            harness = nil
        }
        try await playerEventually("something holds on") {
            player == nil && cut == nil && watch == nil && excerpt == nil && film == nil
        }
    }
}

// MARK: - A series to watch

/// Around the episode of `PlayerHarness`, S1 E3. Its films last thirty seconds and have three shots, each in a color of
/// its own.
@MainActor
enum CutShow {
    static let seconds = 30
    static let series = LibraryFixtures.id(39)
    static let third = episode(1, 3, "In Perpetuity", id: 1)
    static let fourth = episode(1, 4, "A title nobody has seen", id: 2)
    static let nextSeason = episode(2, 1, "Another title nobody has seen", id: 3)
    private static let colors: [(red: Int, green: Int, blue: Int)] =
        [(200, 60, 60), (60, 200, 60), (60, 60, 200), (200, 200, 60), (60, 200, 200), (200, 60, 200)]

    static func episode(_ season: UInt32, _ number: UInt32, _ title: String, id: Int, aired: String? = nil) -> DetailEpisode {
        var file = PlayerHarness.request().subject.file
        file.id = LibraryFixtures.id(0x920 + id)
        return DetailEpisode(id: LibraryFixtures.id(0x400 + id), library: CorpusSession.shows, series: series,
                             seasonNumber: season, episodeNumber: number, title: title,
                             overview: "What happens in \(title)", airDate: aired, file: file)
    }

    static func load(_ episodes: [DetailEpisode], show: DetailSeries? = nil, seasons: [DetailSeason] = []) -> DetailRecordLoad {
        .loaded(.series(show ?? DetailSeries(id: series, library: CorpusSession.shows, title: "Severance"),
                        seasons: seasons, episodes: .available(episodes)), freshness: .fresh)
    }

    static func frame(at seconds: Double, dark: Bool = false) -> PlaybackFrame? {
        let color = dark ? (red: 3, green: 3, blue: 3) : colors[shot(at: UInt64(seconds * 1_000))]
        var buffer: CVPixelBuffer?
        CVPixelBufferCreate(nil, 320, 180, kCVPixelFormatType_32BGRA, nil, &buffer)
        guard let buffer, CVPixelBufferLockBaseAddress(buffer, []) == kCVReturnSuccess else { return nil }
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard let start = CVPixelBufferGetBaseAddress(buffer) else { return nil }
        // Lighter and darker squares: there is something to see.
        let light = UInt32(255) << 24 | UInt32(color.red) << 16 | UInt32(color.green) << 8 | UInt32(color.blue)
        let shade = UInt32(255) << 24 | UInt32(color.red / 2) << 16 | UInt32(color.green / 2) << 8 | UInt32(color.blue / 2)
        for y in 0..<180 {
            let row = (start + y * CVPixelBufferGetBytesPerRow(buffer)).assumingMemoryBound(to: UInt32.self)
            for x in 0..<320 { row[x] = (x / 20 + y / 20).isMultiple(of: 2) ? light : shade }
        }
        return PlaybackFrame(positionMS: UInt64(seconds * 1_000), pixels: buffer)
    }

    static func shot(at positionMS: UInt64) -> Int { Int(positionMS / 10_000) % colors.count }

    /// The shot that a picture is of.
    static func shot(in picture: UIImage) -> Int? {
        guard let image = picture.cgImage, let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        var point = [UInt8](repeating: 0, count: 4)
        point.withUnsafeMutableBytes { bytes in
            let context = CGContext(data: bytes.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                    space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
            context?.interpolationQuality = .high
            context?.draw(image, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        }
        let brightest = Double(point.prefix(3).max() ?? 1)
        func distance(_ color: (red: Int, green: Int, blue: Int)) -> Double {
            zip([color.red, color.green, color.blue], point).reduce(0) { $0 + abs(Double($1.0) / 200 - Double($1.1) / max(1, brightest)) }
        }
        return colors.indices.min { distance(colors[$0]) < distance(colors[$1]) }
    }
}

extension PlayerHarness {
    /// The episode plays from its beginning, and whatever can be known of its series is known.
    static func playing(_ episodes: [DetailEpisode]? = nil, show: DetailSeries? = nil, seasons: [DetailSeason] = [],
                        records: (any DetailRecordSource)? = nil, autoplay: Bool = true,
                        prepare: (FakePlaybackOwner) -> Void = { _ in }) async throws -> PlayerHarness {
        let known = CutShow.load(episodes ?? [CutShow.third, CutShow.fourth], show: show, seasons: seasons)
        let harness = PlayerHarness(records: records ?? FakeDetailRecords([known]), preferences: CutPreferences(autoplay: autoplay))
        harness.owner.screen = { CutShow.frame(at: $0) }
        prepare(harness.owner)
        var request = Self.request(start: .fromBeginning)
        request.subject.series = CutShow.series
        harness.controller.play(request)
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.begin()
        try await playerEventually { harness.controller.status == .playing && harness.controller.cut.watch?.isLooking == true }
        if !(records is SlowRecords) {
            try await playerEventually("the order") { if case .pending = harness.controller.order { false } else { true } }
        }
        return harness
    }

    /// What was opened is there and plays.
    func begin(at seconds: Double = 0) {
        owner.position = PlaybackPosition(seconds: seconds, duration: Double(CutShow.seconds), playing: true)
        owner.phase = .playing
    }

    func pause() {
        owner.position?.playing = false
        owner.phase = .paused
    }

    /// The film goes on, as fast as somebody looks at every second of it.
    func watch(_ seconds: ClosedRange<Int>, of duration: Int = CutShow.seconds) async throws {
        for second in seconds {
            owner.position = PlaybackPosition(seconds: Double(second), duration: Double(duration), playing: true)
            guard let watch = controller.cut.watch, watch.isLooking else {
                try await Task.sleep(for: .milliseconds(5))
                continue
            }
            try await playerEventually("a look at second \(second)", seconds: 10) { watch.placeMS == UInt64(second) * 1_000 }
        }
    }

    /// What plays has reached its end, as the owner says it.
    func finish() throws {
        let request = try XCTUnwrap(owner.plays.last)
        owner.playedFilm = NativePlayedFilm(film: try NativeFilm(file: request.file), request: request,
                                            languages: FilmLanguages(audioLanguage: nil, subtitleLanguage: nil, subtitleMode: nil),
                                            account: nil, dialogue: nil)
        owner.phase = .ended
    }

    func end() async throws {
        try await watch(CutShow.seconds - 1...CutShow.seconds - 1)
        try finish()
        try await playerEventually("the page after it") { controller.cut.stage != nil }
        owner.playedFilm = nil
    }

    /// It ends, and the next one has opened by itself and plays.
    func goToNext() async throws {
        let count = owner.plays.count
        try await end()
        try await playerEventually { owner.plays.count == count + 1 }
        begin()
        try await playerEventually { controller.cut.stage == nil && controller.cut.watch?.isLooking == true }
    }
}

/// Answers once it is told to.
@MainActor
final class SlowRecords: DetailRecordSource {
    private var waiting: [CheckedContinuation<DetailRecordLoad, Never>] = []
    private var known: DetailRecordLoad?

    func record(for item: ItemKey) async -> DetailRecordLoad {
        if let known { return known }
        return await withCheckedContinuation { waiting.append($0) }
    }

    func answer(_ load: DetailRecordLoad) {
        known = load
        let all = waiting
        waiting = []
        for one in all { one.resume(returning: load) }
    }
}

/// Only what these tests ask for. Everything else is as it was shipped.
@MainActor
final class CutPreferences: FerrexPreferenceStore {
    private let autoplay: Bool
    init(autoplay: Bool) { self.autoplay = autoplay }

    func value<Value: Codable & Sendable>(_ key: DevicePreferenceKey<Value>) -> Value {
        let chosen: Any? = switch key.name {
        case SettingsPreferenceKeys.autoplayNextEpisode.name: autoplay
        // Nothing turns the screen while a test looks at it.
        case SettingsPreferenceKeys.playerOrientation.name: PlayerOrientationPreference(locked: false, orientation: .portrait)
        default: nil
        }
        return chosen as? Value ?? key.defaultValue
    }
    func set<Value: Codable & Sendable>(_ value: Value, for key: DevicePreferenceKey<Value>) {}
    func reset<Value: Codable & Sendable>(_ key: DevicePreferenceKey<Value>) {}
    func value<Value: Codable & Sendable>(_ key: AccountPreferenceKey<Value>, in scope: AccountPreferenceScope) -> Value { key.defaultValue }
    func set<Value: Codable & Sendable>(_ value: Value, for key: AccountPreferenceKey<Value>, in scope: AccountPreferenceScope) {}
    func reset<Value: Codable & Sendable>(_ key: AccountPreferenceKey<Value>, in scope: AccountPreferenceScope) {}
    func removeAll(in scope: AccountPreferenceScope) {}
}
