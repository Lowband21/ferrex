import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Drive the same shell, play intent, and observation path as the foreground
/// player. Only the authenticated channel transport and native owner are fakes.
@MainActor
final class ChannelPortDouble: ChannelPlaybackPort {
    var retainedResume = true
    var lastInLineup = false
    var lineupRevision: UInt64 = 0
    var delayLineup = false

    func playerOrder() async throws -> PlayerChannelOrder {
        if delayLineup { await withCheckedContinuation { waiting = $0 } }
        let item = ContentId(kind: .episode, mediaId: PlayerHarness.item)
        func row(_ key: String) -> ChannelProgramme {
            ChannelProgramme(item: item, key: key, title: "Coast", durationMs: 90_000, resumeMs: 12_000, locked: false, turn: nil)
        }
        let snapshot = ChannelPlaybackLineup(cursor: 1, replaying: false, entries: [nil, row("current"), row("repeat")],
            forecast: ChannelForecast(programme: [row("preview")], refreshAfterMs: 1000, stale: false, more: true))
        let rows = ["current", "repeat", "preview"].map {
            ChannelRow(id: $0, title: "Coast", route: nil, resumeMS: nil, durationMS: nil, locked: false)
        }
        return try PlayerChannelOrder(order: snapshot, rows: rows, deadline: .now.advanced(by: .seconds(1)))
    }
    var delayTune = false
    var delayCheckpoint = false
    var delayPause = false
    var waiting: CheckedContinuation<Void, Never>?
    var writes: [(ChannelControl, ChannelSample?)] = []
    var finished: [Bool] = []
    var resolutions = 0
    var invalidRoute = false
    var finite = false
    /// Where each title begins.
    var startMs: UInt64 = 65_875
    var checkpointLost = false
    var starts = 0
    /// Nobody answers. What was sent last stays open.
    var away = false
    var leavesAfter: ChannelControl?
    private var open: ChannelControl?
    /// How often an open command was sent again.
    private(set) var repeats = 0

    func answer() {
        let next = waiting
        waiting = nil
        next?.resume()
    }

    func tune(_ action: ChannelTune) async throws -> ChannelPlaybackView {
        starts += 1
        if delayTune { await withCheckedContinuation { waiting = $0 } }
        return value(load: true)
    }

    func control(_ action: ChannelControl, sample: ChannelSample?) async throws -> ChannelPlaybackView {
        XCTAssertNil(open, "no other command may follow one that nobody has answered")
        writes.append((action, sample))
        open = action
        return try await reply(to: action)
    }

    func again() async throws -> ChannelPlaybackView {
        repeats += 1
        return try await reply(to: XCTUnwrap(open))
    }

    private func reply(to action: ChannelControl) async throws -> ChannelPlaybackView {
        if action == .pause && delayPause { await withCheckedContinuation { waiting = $0 } }
        if action == .checkpoint && delayCheckpoint { await withCheckedContinuation { waiting = $0 } }
        if away { throw ChannelDeliveryError.away }
        if action == .checkpoint && checkpointLost { throw ChannelDeliveryError.uncertain }
        open = nil
        if action == leavesAfter { away = true }
        return value(load: action == .next || action == .ended, paused: action == .pause)
    }

    private func value(load: Bool, paused: Bool = false) -> ChannelPlaybackView {
        let item = ContentId(kind: .episode, mediaId: PlayerHarness.item)
        let view = ChannelSessionView(revision: UInt64(2 + writes.count), definitionRevision: 1, channelId: LibraryFixtures.id(73),
                                      kind: finite ? .finite : .personal, phase: paused ? .paused : .playing, item: item, currentTitle: nil,
                                      positionMs: startMs, durationMs: 3_300_000)
        return ChannelPlaybackView(session: view, load: load ? item : nil, startMs: startMs,
                                   canNext: true, canPrevious: false, canSkipTurn: true, canExit: true)
    }

    func resolve(_ item: ContentId) async throws -> (DetailPlaybackSubject, String) {
        resolutions += 1
        if away { throw ChannelDeliveryError.away }
        if invalidRoute { throw ChannelDeliveryError.changed }
        let request = PlayerHarness.request()
        return (request.subject, request.title)
    }
    func finished(uncertain: Bool) { finished.append(uncertain) }
}

@MainActor
final class ChannelPlayerTests: XCTestCase {
    private func start(_ port: ChannelPortDouble) -> PlayerHarness {
        let harness = PlayerHarness()
        XCTAssertTrue(harness.controller.playChannel(.resume, title: "Evenings", caller: PlayerHarness.caller, port: port))
        return harness
    }

    private func position(_ id: UUID, _ ms: UInt64, ended: Bool = false) -> NativeChannelPosition {
        .init(id: id, positionMS: ms, durationMS: 3_300_000, ended: ended)
    }

    func testBackBeforeDispatchNeverStartsOrReleasesAnotherChannel() async throws {
        let port = ChannelPortDouble()
        let h = start(port)
        h.controller.close()
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.starts, 0)
        XCTAssertTrue(port.writes.isEmpty)
        XCTAssertTrue(h.owner.plays.isEmpty)
        XCTAssertEqual(h.layers.ended.count, 1)
    }

    func testShortInterruptionWaitsForBothPauseAndResumeAcknowledgements() async throws {
        let port = ChannelPortDouble()
        port.delayPause = true
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let session = try XCTUnwrap(h.controller.channel)
        let launch = try XCTUnwrap(session.launch)
        session.paused(position(launch, 67_012))
        try await playerEventually { port.waiting != nil }
        session.resume()
        XCTAssertTrue(session.changing)
        XCTAssertEqual(h.owner.resumes, 0)
        port.answer()
        try await playerEventually { h.owner.resumes == 1 }
        XCTAssertEqual(port.writes.map(\.0), [.pause, .resume])
        XCTAssertNil(port.writes.last?.1)
        XCTAssertEqual(h.owner.plays.count, 1)
        h.controller.close()
        try await playerEventually { !port.finished.isEmpty }
    }

    func testUpcomingRetainsRequiredOccurrencesAndUndoesByIdentity() {
        let rows = ["first", "required", "last"].map {
            ChannelRow(id: $0, title: "Same episode", route: nil, resumeMS: 0, durationMS: nil, locked: $0 == "required")
        }
        var order = UpcomingOrder(rows)
        order.remove("required")
        order.move(IndexSet(integer: 6), to: 0)
        order.move("absent", to: .top)
        order.move("first", to: .top)
        XCTAssertFalse(order.canUndo)
        order.move("required", to: .bottom)
        XCTAssertEqual(order.rows.map(\.id), ["first", "last", "required"])
        order.move("required", to: .top)
        XCTAssertEqual(order.rows.map(\.id), ["required", "first", "last"])
        order.undo()
        order.undo()
        XCTAssertFalse(order.canUndo)
        order.move(IndexSet(integer: 2), to: 0)
        XCTAssertEqual(order.rows.map(\.id), ["last", "first", "required"])
        order.remove("first")
        XCTAssertEqual(order.rows.map(\.id), ["last", "required"])
        XCTAssertEqual(order.originalPosition("last"), 3)
        XCTAssertEqual(order.removed.map(\.id), ["first"])
        order.shift("first", by: -1)
        order.shift("last", by: -1)
        order.shift("required", by: -1)
        XCTAssertEqual(order.rows.map(\.id), ["required", "last"])
        order.undo()
        XCTAssertEqual(order.rows.map(\.id), ["last", "required"])
        order.undo()
        XCTAssertTrue(order.changed)
        order.undo()
        XCTAssertFalse(order.changed)
        XCTAssertFalse(order.canUndo)
    }

    func testJoiningAnotherScreenNeedsNeitherItsTicketNorTransferSupport() {
        let other = ChannelModeView(revision: 1, generation: 1, active: "a", onThisDevice: false, sessions: [])
        let here = ChannelModeView(revision: 1, generation: 1, active: "a", onThisDevice: true, sessions: [])
        XCTAssertEqual(GuideGroupAction(progress: .shared, mode: nil), .together)
        XCTAssertEqual(GuideGroupAction(progress: .shared, mode: other), .together)
        XCTAssertEqual(GuideGroupAction(progress: .individual, mode: other), .join)
        XCTAssertNil(GuideGroupAction(progress: .individual, mode: here))
        XCTAssertEqual(GuideGroupAction(progress: nil, mode: other), .join)
    }

    func testNativeGuideActionsRequireConfirmationForOtherDevicesAndFreshSession() throws {
        func choice(_ revision: UInt64 = 1, kind: ChannelKind = .finite, generation: UInt64 = 1,
                    active: String? = nil, here: Bool = false, takeover: Bool = true, unstarted: Bool = false,
                    updated: Bool = false, stale: Bool = false, phase: ChannelPhase = .paused,
                    skip: ChannelTune? = nil) -> GuideAction? {
            let card = ChannelCard(id: "a", revision: revision, title: "Nights", kind: kind, archived: false,
                                   unavailable: false, count: 2, following: false)
            func saved(_ revision: UInt64) -> ChannelSessionView {
                ChannelSessionView(revision: revision, definitionRevision: 1, channelId: card.id, kind: kind,
                                   phase: phase, item: nil, currentTitle: nil, positionMs: 0, durationMs: nil)
            }
            let programme = ChannelSessionProgramme(session: saved(stale ? 2 : 1), current: nil, remaining: [], offset: 0,
                                                    canMoveFirst: unstarted, incomplete: false, independent: false)
            let mode = ChannelModeView(revision: 1, generation: generation, active: active,
                                       onThisDevice: here, sessions: [saved(1)])
            return GuideAction(card, mode: mode, programme: programme, takeover: takeover, updated: updated, skip: skip)
        }
        XCTAssertNil(choice(active: "a", here: true, skip: .skipTitle))
        XCTAssertNil(choice(active: "a", phase: .needsAttention, skip: .skipTitle))
        XCTAssertNil(choice(active: "a", here: true, stale: true, phase: .needsAttention, skip: .skipTitle))
        XCTAssertNil(choice(active: "a", here: true, phase: .needsAttention, skip: .skipTurn))
        let turn = choice(kind: .personal, active: "a", here: true, phase: .needsAttention, skip: .skipTurn)
        let title = choice(kind: .personal, active: "a", here: true, phase: .needsAttention, skip: .skipTitle)
        XCTAssertEqual(turn?.label, "Next turn")
        XCTAssertEqual(title?.label, "Skip title")
        XCTAssertNotEqual(turn?.confirmation, title?.confirmation)
        let end = choice(active: "a", here: true, phase: .needsAttention, skip: .skipTitle)
        XCTAssertEqual(end?.command, .skipTitle)
        XCTAssertTrue(end?.confirmation?.contains("ends this lineup") == true)
        XCTAssertEqual(choice(unstarted: true)?.command, .start)
        XCTAssertNil(choice(unstarted: true, updated: true))
        XCTAssertEqual(choice(2, unstarted: true, updated: true)?.command, .start)
        let reviewed = choice(2, updated: true)
        XCTAssertTrue(reviewed?.confirmation?.contains("saved place") == true)
        XCTAssertEqual(choice(2)?.command, .resume)
        XCTAssertNotEqual(choice(2, generation: 2, updated: true), reviewed)
        XCTAssertNotEqual(choice(3, updated: true), reviewed)
        XCTAssertNil(choice(3, kind: .personal, updated: true))
        XCTAssertEqual(choice()?.command, .resume)
        XCTAssertNil(choice(2, active: "a", updated: true))
        XCTAssertNil(choice(active: "a", takeover: false))
        XCTAssertEqual(choice(active: "a")?.command, .takeOver)
        XCTAssertNotNil(choice(active: "a")?.confirmation)
        for kind in [ChannelKind.finite, .personal] {
            let saved = choice(kind: kind, active: "a")
            XCTAssertEqual(saved?.localCommand(idle: true, confirmedMove: false), .acquireIdle)
            XCTAssertNil(saved?.localCommand(idle: false, confirmedMove: false))
            XCTAssertEqual(saved?.localCommand(idle: false, confirmedMove: true), .takeOver)
            XCTAssertEqual(saved?.localCommand(idle: true, confirmedMove: true), .acquireIdle)
        }
        XCTAssertEqual(choice(active: "a", here: true)?.command, .resume)
        XCTAssertNil(choice(active: "a", here: true)?.confirmation)
        XCTAssertNil(choice(active: "a", here: true, stale: true))
    }

    func testLateTuneAfterBackReleasesWithoutResolvingALibraryFile() async throws {
        let port = ChannelPortDouble()
        port.delayTune = true
        let h = start(port)
        try await playerEventually { port.waiting != nil }
        h.controller.close()
        port.answer()
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.exit])
        XCTAssertNil(port.writes.first?.1)
        XCTAssertEqual(port.resolutions, 0)
        XCTAssertTrue(h.owner.plays.isEmpty)
        XCTAssertEqual(h.layers.ended.count, 1)
        XCTAssertFalse(h.controller.presented)
    }

    func testRetainedPauseAndResumeUseOneEngineAndNeverReadOrdinaryResume() async throws {
        let port = ChannelPortDouble()
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let request = try XCTUnwrap(h.owner.plays.first)
        let id = try XCTUnwrap(request.channelLaunchID)
        XCTAssertEqual(request.startMS, 65_875)
        XCTAssertTrue(request.together, "the channel says where the film is, even to one viewer")
        XCTAssertNil(h.controller.partySource)
        h.owner.channelPosition = position(id, 67_430)
        h.owner.phase = .playing
        try await playerEventually { h.controller.status == .playing }
        h.owner.film = SourceSample.film
        XCTAssertEqual(h.controller.film?.sources, [], "a channel has a clock of its own")
        h.controller.togglePlay()
        h.owner.phase = .paused
        try await playerEventually { h.controller.channel?.view?.session.phase == .paused && h.controller.status == .paused }
        XCTAssertEqual(port.writes.first?.1?.positionMs, 67_430)
        h.controller.togglePlay()
        try await playerEventually { h.owner.resumes == 1 }
        XCTAssertNil(port.writes.last?.1)
        XCTAssertEqual(h.owner.plays.count, 1)
        XCTAssertTrue(h.server.requests.isEmpty)
        h.owner.channelPosition = position(id, 70_900)
        h.controller.close()
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.pause, .resume, .exit])
        XCTAssertEqual(port.writes.last?.1?.positionMs, 70_900)
        XCTAssertEqual(h.layers.started.count, 1)
        XCTAssertEqual(h.layers.ended.count, 1)
    }

    func testCheckpointWhichWithdrawsATitleInvalidatesTheOpenLineupWithoutReloadingTheEngine() async throws {
        let port = ChannelPortDouble()
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let session = try XCTUnwrap(h.controller.channel)
        let id = try XCTUnwrap(session.launch)
        let start = ContinuousClock.now
        session.observed(position(id, 70_000), now: start)
        port.delayLineup = true
        let read = Task { @MainActor in try await session.playerOrder() }
        try await playerEventually { port.waiting != nil }
        port.lineupRevision = 1
        session.observed(position(id, 82_000), now: start.advanced(by: .seconds(12)))
        try await playerEventually { session.lineupRevision == 1 }
        port.answer()
        do {
            _ = try await read.value
            XCTFail("A withdrawn programme survived a checkpoint")
        } catch ChannelDeliveryError.changed {}
        XCTAssertEqual(session.launch, id)
        XCTAssertEqual(h.owner.plays.count, 1)
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint])
        h.controller.close()
        try await playerEventually { !port.finished.isEmpty }
    }

    func testPlayerLineupKeepsUnavailableSlotsAndRejectsALateOpenAcrossRepeatedMedia() async throws {
        let port = ChannelPortDouble()
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let session = try XCTUnwrap(h.controller.channel)
        let order = try await session.playerOrder()
        XCTAssertEqual(order.earlier.count, 1)
        XCTAssertNil(order.earlier.first?.title)
        XCTAssertEqual(order.current.id, "current")
        XCTAssertEqual(order.upcoming.map(\.id), ["repeat"])
        let expires = try XCTUnwrap(order.deadline)
        XCTAssertEqual(order.preview(at: expires.advanced(by: .milliseconds(-1))).map(\.id), ["preview"])
        XCTAssertTrue(order.preview(at: expires).isEmpty)
        XCTAssertTrue(port.writes.isEmpty)
        port.delayLineup = true
        let read = Task { @MainActor in try await session.playerOrder() }
        try await playerEventually { port.waiting != nil }
        h.controller.changeProgramme(.next, generation: h.controller.playbackGeneration)
        try await playerEventually { h.owner.plays.count == 2 }
        port.answer()
        do {
            _ = try await read.value
            XCTFail("The older lineup outlived its occurrence")
        } catch ChannelDeliveryError.changed {}
        XCTAssertEqual(port.writes.map(\.0), [.next])
        h.controller.close()
        try await playerEventually { !port.finished.isEmpty }
    }

    func testCheckpointThenNextSerializesAndOldEngineCannotReportForNewOccurrence() async throws {
        let port = ChannelPortDouble()
        port.delayCheckpoint = true
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let session = try XCTUnwrap(h.controller.channel)
        let first = try XCTUnwrap(session.launch)
        let start = ContinuousClock.now
        session.observed(position(first, 67_100), now: start)
        session.observed(position(first, 81_245), now: start.advanced(by: .seconds(14)))
        try await playerEventually { port.waiting != nil }
        let generation = h.controller.playbackGeneration
        h.controller.changeProgramme(.next, generation: generation)
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint])
        port.answer()
        try await playerEventually { h.owner.plays.count == 2 }
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint, .next])
        XCTAssertEqual(port.writes.compactMap { $0.1?.sequence }, [1, 2])
        XCTAssertNotEqual(session.launch, first)
        h.controller.changeProgramme(.next, generation: generation)
        XCTAssertFalse(session.changing)
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint, .next])
        XCTAssertEqual(h.layers.started.count, 1)
        h.owner.channelPosition = position(first, 90_000)
        h.controller.close()
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.last?.0, .exit)
        XCTAssertNil(port.writes.last?.1)
    }

    func testOnlyConfirmedEOFContinuesAndCannotBecomeAPlainRetry() async throws {
        let port = ChannelPortDouble()
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let first = try XCTUnwrap(h.controller.channel?.launch)
        h.owner.channelPosition = position(first, 3_300_000, ended: true)
        h.owner.phase = .ended
        try await playerEventually { h.owner.plays.count == 2 }
        XCTAssertEqual(port.writes.map(\.0), [.ended])
        XCTAssertEqual(h.layers.started.count, 1)
        XCTAssertNil(h.controller.cut.stage, "a channel goes on by itself")
        XCTAssertFalse(h.owner.watchesPictures)
        h.owner.phase = .ended // still only an old launch's confirmation
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.ended, .exit])
        XCTAssertFalse(h.controller.canRetry)
        XCTAssertTrue(h.server.requests.isEmpty)
        h.controller.close()
    }

    func testInterruptedStreamRetainsTheTitleWhileALateCheckpointSettles() async throws {
        let port = ChannelPortDouble()
        port.delayCheckpoint = true
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let session = try XCTUnwrap(h.controller.channel)
        let launch = try XCTUnwrap(session.launch)
        let start = ContinuousClock.now
        session.observed(position(launch, 3_270_000), now: start)
        session.observed(position(launch, 3_281_000), now: start.advanced(by: .seconds(11)))
        try await playerEventually { port.waiting != nil }
        h.owner.channelPosition = position(launch, 3_283_000)
        h.owner.phase = .stopped(.streamFailed)
        try await playerEventually { session.changing }
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint])
        port.answer()
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint, .loadFailed])
        XCTAssertNil(port.writes.last?.1)
        XCTAssertEqual(h.owner.plays.count, 1)
        XCTAssertEqual(h.layers.ended.count, 1)
        XCTAssertFalse(h.controller.canRetry)
        h.controller.close()
    }

    func testClosingDuringLibraryLookupReleasesOnlyTheActiveDirective() async throws {
        let port = ChannelPortDouble()
        port.invalidRoute = true
        port.finite = true
        let engine = DelayedLibraryEngine()
        let session = ChannelPlayerSession(title: "One slot", caller: PlayerHarness.caller, port: port, player: engine)
        session.begin(.resume)
        try await playerEventually { engine.waiting != nil }
        let launch = try XCTUnwrap(session.launch)
        XCTAssertTrue(session.acceptsLibrary(launch))
        XCTAssertFalse(session.acceptsLibrary(UUID()))
        XCTAssertEqual(engine.item?.mediaId, PlayerHarness.item)
        XCTAssertEqual(engine.position, 65_875)
        session.close(nil)
        XCTAssertFalse(session.acceptsLibrary(launch))
        engine.waiting?.resume()
        engine.waiting = nil
        try await playerEventually { session.done }
        XCTAssertEqual(port.writes.map(\.0), [.exit])
        XCTAssertNil(port.writes.first?.1)
        XCTAssertNil(session.library)
    }

    func testMissingFileReportsLoadFailureWithoutAnInventedObservation() async throws {
        let port = ChannelPortDouble()
        port.invalidRoute = true
        let h = start(port)
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.loadFailed])
        XCTAssertNil(port.writes.first?.1)
        XCTAssertTrue(h.owner.plays.isEmpty)
        XCTAssertFalse(h.controller.canRetry)
        h.controller.close()
    }

    func testAChannelSaysThatTheAccountMayPlayNoFilms() async throws {
        let port = ChannelPortDouble()
        let h = start(port)
        h.owner.playError = PlaybackTransportError.notAllowed
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.loadFailed])
        XCTAssertEqual(h.controller.status, .failed(.refused(PlayerFailure.notAllowed.message)))
        XCTAssertFalse(h.controller.canRetry)
        h.controller.close()
    }

    func testLostCheckpointStopsInsteadOfSendingAnUnboundNextOrRetry() async throws {
        let port = ChannelPortDouble()
        port.checkpointLost = true
        let h = start(port)
        try await playerEventually { h.owner.plays.count == 1 }
        let session = try XCTUnwrap(h.controller.channel)
        let id = try XCTUnwrap(session.launch)
        session.observed(position(id, 70_000))
        session.observed(position(id, 81_000), now: ContinuousClock.now.advanced(by: .seconds(11)))
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.finished, [true])
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint])
        XCTAssertFalse(h.controller.canRetry)
        XCTAssertEqual(h.owner.stops, 1)
        h.controller.close()
    }

    // MARK: A server that restarts

    private func playing(_ port: ChannelPortDouble, limit: Duration = .seconds(30)) async throws
        -> (PlayerHarness, ChannelPlayerSession, UUID) {
        let harness = PlayerHarness()
        harness.controller.patience = .init(pauses: [.milliseconds(20)], limit: limit)
        XCTAssertTrue(harness.controller.playChannel(.resume, title: "Evenings", caller: PlayerHarness.caller, port: port))
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.phase = .playing
        try await playerEventually { harness.controller.status == .playing }
        let session = try XCTUnwrap(harness.controller.channel)
        return (harness, session, try XCTUnwrap(session.launch))
    }

    func testWhatPlaysGoesOnThroughARestartAndItsPlaceIsSentOnceMore() async throws {
        let port = ChannelPortDouble()
        let (h, session, launch) = try await playing(port)
        let start = ContinuousClock.now
        func observe(_ ms: UInt64, after seconds: Int) {
            session.observed(position(launch, ms), now: start.advanced(by: .seconds(seconds)))
        }
        observe(70_000, after: 0)
        port.away = true
        observe(81_000, after: 11)
        try await playerEventually { port.writes.count == 1 }
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(port.repeats, 0, "nobody waits for it")
        XCTAssertFalse(h.controller.awaitsServer)
        XCTAssertFalse(session.changing)
        observe(93_000, after: 23)
        try await playerEventually { port.repeats == 1 }
        port.away = false
        observe(105_000, after: 35)
        try await playerEventually { port.repeats == 2 }
        observe(117_000, after: 47)
        try await playerEventually { port.writes.count == 2 }
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint, .checkpoint])
        XCTAssertEqual(port.writes.compactMap { $0.1?.positionMs }, [81_000, 117_000])
        XCTAssertEqual(h.owner.stops, 0)
        XCTAssertEqual(h.owner.plays.count, 1)
        XCTAssertEqual(h.controller.status, .playing)
        h.controller.close()
        try await playerEventually { port.finished == [false] }
    }

    func testAnEndedTitleIsFollowedByTheNextOneOnceTheServerIsBack() async throws {
        let port = ChannelPortDouble()
        let (h, _, launch) = try await playing(port)
        port.away = true
        h.owner.channelPosition = position(launch, 3_300_000, ended: true)
        h.owner.phase = .ended
        try await playerEventually { port.repeats >= 3 }
        XCTAssertTrue(h.controller.awaitsServer)
        XCTAssertGreaterThanOrEqual(h.owner.looks, 3)
        XCTAssertEqual(h.controller.status, .resolving("Checking channel…"))
        XCTAssertTrue(h.controller.presented)
        XCTAssertTrue(port.finished.isEmpty)
        port.away = false
        try await playerEventually { h.owner.plays.count == 2 }
        XCTAssertFalse(h.controller.awaitsServer)
        XCTAssertEqual(port.writes.map(\.0), [.ended], "one command, however often it was sent")
        XCTAssertNotEqual(h.owner.plays.last?.channelLaunchID, launch)
        XCTAssertEqual(h.layers.started.count, 1)
        h.controller.close()
        try await playerEventually { port.finished == [false] }
    }

    func testAChannelEndsOnceTheServerStaysAway() async throws {
        let port = ChannelPortDouble()
        let (h, _, launch) = try await playing(port, limit: .milliseconds(150))
        port.away = true
        h.owner.channelPosition = position(launch, 3_300_000, ended: true)
        h.owner.phase = .ended
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.finished, [true])
        XCTAssertGreaterThan(port.repeats, 1)
        XCTAssertFalse(h.controller.awaitsServer)
        guard case .failed(.refused) = h.controller.status else { return XCTFail("It has to say so: \(h.controller.status)") }
        h.controller.close()
    }

    func testWhatTheViewerWantsFollowsTheUnansweredPlace() async throws {
        let port = ChannelPortDouble()
        let (h, session, launch) = try await playing(port)
        let start = ContinuousClock.now
        session.observed(position(launch, 70_000), now: start)
        port.away = true
        session.observed(position(launch, 81_000), now: start.advanced(by: .seconds(11)))
        try await playerEventually { port.writes.count == 1 }
        h.owner.channelPosition = position(launch, 84_000)
        h.controller.changeProgramme(.next, generation: h.controller.playbackGeneration)
        try await playerEventually { port.repeats >= 2 }
        XCTAssertTrue(h.controller.awaitsServer)
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint])
        port.away = false
        try await playerEventually { h.owner.plays.count == 2 }
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint, .next])
        XCTAssertEqual(port.writes.compactMap { $0.1?.sequence }, [1, 2])
        XCTAssertEqual(port.writes.last?.1?.positionMs, 84_000)
        h.controller.close()
        try await playerEventually { port.finished == [false] }
    }

    func testAPauseWaitsForTheServerAndPlayIsRememberedMeanwhile() async throws {
        let port = ChannelPortDouble()
        let (h, session, launch) = try await playing(port)
        h.owner.channelPosition = position(launch, 72_000)
        port.away = true
        h.controller.togglePlay()
        h.owner.phase = .paused
        try await playerEventually { h.controller.status == .paused && port.repeats >= 2 }
        XCTAssertTrue(session.changing)
        XCTAssertTrue(h.controller.awaitsServer)
        session.resume()
        XCTAssertEqual(h.owner.resumes, 0)
        port.away = false
        try await playerEventually { h.owner.resumes == 1 }
        XCTAssertEqual(port.writes.map(\.0), [.pause, .resume])
        XCTAssertEqual(h.owner.plays.count, 1)
        h.controller.close()
        try await playerEventually { port.finished == [false] }
    }

    func testTheNextTitleWaitsForItsDetailsAndForItsStart() async throws {
        let port = ChannelPortDouble()
        let (h, session, first) = try await playing(port)
        port.leavesAfter = .ended
        h.owner.playError = PlaybackTransportError.ticketUnavailable
        h.owner.channelPosition = position(first, 3_300_000, ended: true)
        h.owner.phase = .ended
        try await playerEventually { port.resolutions >= 4 }
        XCTAssertTrue(h.controller.awaitsServer)
        XCTAssertEqual(h.owner.plays.count, 1)
        port.away = false
        try await playerEventually("the title is known, and asked for again") { h.owner.plays.count >= 4 }
        XCTAssertTrue(h.controller.awaitsServer)
        let launch = try XCTUnwrap(session.launch)
        XCTAssertNotEqual(launch, first)
        h.owner.playError = nil
        try await playerEventually { !h.controller.awaitsServer }
        XCTAssertEqual(h.owner.plays.last?.channelLaunchID, launch)
        XCTAssertEqual(h.owner.plays.last?.startMS, 65_875)
        XCTAssertEqual(port.writes.map(\.0), [.ended], "the title is not to blame")
        XCTAssertTrue(port.finished.isEmpty)
        h.controller.close()
        try await playerEventually { port.finished == [false] }
    }

    func testATitleThatNeverBeginsIsNotReportedAsBroken() async throws {
        let port = ChannelPortDouble()
        let (h, _, _) = try await playing(port, limit: .milliseconds(150))
        h.owner.playError = PlaybackTransportError.ticketUnavailable
        h.controller.changeProgramme(.next, generation: h.controller.playbackGeneration)
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.finished, [true])
        XCTAssertEqual(port.writes.map(\.0), [.next])
        XCTAssertGreaterThan(h.owner.plays.count, 2)
        h.controller.close()
    }

    /// A film waits two minutes for its server before it stops. Then the title is not to blame.
    func testATitleThatStopsWhileTheServerIsAwayIsNotReportedAsBroken() async throws {
        for early in [false, true] {
            let port = ChannelPortDouble()
            let (h, session, launch) = try await playing(port)
            let start = ContinuousClock.now
            session.observed(position(launch, 70_000), now: start)
            port.delayCheckpoint = early
            port.away = true
            session.observed(position(launch, 81_000), now: start.advanced(by: .seconds(11)))
            if early { try await playerEventually { port.waiting != nil } }
            else {
                try await playerEventually { port.writes.count == 1 }
                try await Task.sleep(for: .milliseconds(50))
            }
            h.owner.phase = .stopped(.streamFailed)
            if early {
                // Its place is still on its way, and gets no answer either.
                try await playerEventually { session.changing }
                port.answer()
            }
            try await playerEventually { !port.finished.isEmpty }
            XCTAssertEqual(port.finished, [true])
            XCTAssertEqual(port.writes.map(\.0), [.checkpoint])
            XCTAssertEqual(port.repeats, 0)
            XCTAssertFalse(h.controller.awaitsServer)
            h.controller.close()
        }
    }

    func testAReportOfABrokenTitleIsNotSentAgainLater() async throws {
        let port = ChannelPortDouble()
        let (h, _, launch) = try await playing(port)
        h.owner.channelPosition = position(launch, 70_000)
        port.away = true
        h.owner.phase = .stopped(.streamFailed)
        try await playerEventually { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.loadFailed])
        XCTAssertEqual(port.repeats, 0)
        XCTAssertEqual(port.finished, [true])
        h.controller.close()
    }

    func testClosingDoesNotWaitAndLetsTheChannelGoOnceTheServerIsBack() async throws {
        let port = ChannelPortDouble()
        let (h, _, launch) = try await playing(port)
        port.away = true
        h.owner.channelPosition = position(launch, 70_900)
        h.controller.close()
        XCTAssertFalse(h.controller.presented)
        XCTAssertFalse(h.controller.awaitsServer)
        XCTAssertEqual(h.layers.ended.count, 1)
        try await playerEventually { port.repeats >= 2 }
        XCTAssertTrue(port.finished.isEmpty)
        port.away = false
        try await playerEventually { port.finished == [false] }
        XCTAssertEqual(port.writes.map(\.0), [.exit])
        XCTAssertEqual(port.writes.last?.1?.positionMs, 70_900)
        XCTAssertEqual(h.controller.status, .idle)
    }
}

@MainActor
private final class DelayedLibraryEngine: ChannelEngine {
    var item: ContentId?
    var position: UInt64?
    var waiting: CheckedContinuation<Void, Never>?
    func playConfirmed(_ session: ChannelPlayerSession, request: DetailPlayRequest) { XCTFail("Unexpected regular play") }
    func resumeConfirmed(_ session: ChannelPlayerSession) { XCTFail("Unexpected resume") }
    func channelFinished(_ session: ChannelPlayerSession, failure: String?) { XCTAssertNil(failure) }
    func resolveLibrary(_ session: ChannelPlayerSession, item: ContentId, position: UInt64, launch: UUID) async throws -> CatalogBrowser {
        self.item = item
        self.position = position
        await withCheckedContinuation { waiting = $0 }
        throw ChannelDeliveryError.changed
    }
}
