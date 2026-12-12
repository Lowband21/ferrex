import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Series Play, watch writes and the episode badges the slice review found wrong.
final class DetailPlayAndWatchTests: XCTestCase {
    private typealias F = DetailFixtures

    /// The server's next-up wins only when the page has a playable file for
    /// it; otherwise Rust picks over the playable episodes (Android's rule).
    @MainActor
    func testSeriesPlayIgnoresANextUpWithoutAPlayableFile() {
        var watch = F.seriesWatch
        watch.series?.nextUp = DetailNextUp(episode: F.episodeKey(2, 1), seasonNumber: 2, episodeNumber: 1)
        let episodes = [F.episode(0, 1)] + F.seasonOneEpisodes + [F.episode(2, 1, playable: false), F.episode(2, 2)]
        let record = DetailRecord.series(F.series(), seasons: F.seasons, episodes: .available(episodes))
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: F.seriesItem, record: record, watch: watch,
                                                          readiness: F.online))
        XCTAssertEqual(media(plan.targets.next?.target), F.episodeKey(1, 3), "The in-progress playable episode plays")
        XCTAssertEqual(plan.targets.next?.coordinates, DetailEpisodeCoordinates(season: 1, episode: 3))
    }

    /// Every Play names the item it reports progress for and the media file
    /// the player loads; an item without a file never plays.
    @MainActor
    func testEveryPlayCarriesItsItemAndFile() async throws {
        let movie = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        let movieModel = movie.model(F.movieItem)
        await movieModel.load()
        await movieModel.activate(try XCTUnwrap(movieModel.actions.layout.primary), shownAt: movieModel.actions.revision)
        XCTAssertEqual(movie.playback.requests.map(\.subject), [
            DetailPlaybackSubject(media: F.movieKey, kind: .movie, library: nil, file: F.file(F.movieFileKey, "The Long Walk.mkv")),
        ])

        let series = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: F.seriesWatch)
        let seriesModel = series.model(F.seriesItem)
        await seriesModel.load()
        await seriesModel.activate(try XCTUnwrap(seriesModel.actions.layout.primary), shownAt: seriesModel.actions.revision)
        let rail = try XCTUnwrap(seriesModel.rails.first { $0.kind == .episodes })
        seriesModel.play(try XCTUnwrap(rail.items.first))
        XCTAssertEqual(series.playback.requests.map(\.subject.media), [F.episodeKey(1, 3), F.episodeKey(1, 1)])
        XCTAssertEqual(series.playback.requests.map(\.subject.file.id), [F.episodeFileKey(1, 3), F.episodeFileKey(1, 1)])
        XCTAssertEqual(series.playback.requests.map(\.subject.kind), [.episode, .episode])
        XCTAssertEqual(series.playback.requests.first?.subject.file.audioCodec, "dca", "the engine facts travel with the file")

        let fileless = DetailRecord.series(F.series(), seasons: F.seasons, episodes: .available([F.episode(1, 1, playable: false)]))
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: F.seriesItem, record: fileless, watch: F.seriesWatch,
                                                          readiness: F.online))
        XCTAssertNil(plan.targets.next)
        XCTAssertNil(plan.targets.first)
        XCTAssertNil(try XCTUnwrap(plan.content.rails.first { $0.kind == .episodes }?.items.first).play)
        var noFile = F.movie
        noFile.file = nil
        XCTAssertFalse(noFile.playable)
        let moviePlan = DetailPagePlanner.plan(DetailPlanInput(item: F.movieItem, record: .movie(noFile),
                                                               watch: F.movieInProgress, readiness: F.online))
        XCTAssertNil(moviePlan.targets.item, "a movie without a file offered Play")
    }

    /// Until the watch read answers, series Play checks progress instead of
    /// offering the first episode from the start; a failed read says so.
    @MainActor
    func testSeriesPlayWaitsForTheWatchRead() {
        let loading = DetailPagePlanner.plan(DetailPlanInput(item: F.seriesItem, record: F.seriesRecord(),
                                                             watch: DetailWatchSnapshot(), readiness: F.online))
        XCTAssertEqual(progress(loading.facts.playback), .loading)
        let plays = detailPageView(facts: loading.facts).actions.filter {
            if case .play = $0.effect { return true }
            return false
        }
        XCTAssertFalse(plays.contains(where: \.isEnabled), "No start is offered before the watch read answers")

        let failed = DetailPagePlanner.plan(DetailPlanInput(
            item: F.seriesItem, record: F.seriesRecord(),
            watch: DetailWatchSnapshot(availability: .unavailable(message: "Watch service offline")), readiness: F.online))
        XCTAssertEqual(progress(failed.facts.playback), .unavailable(message: "Watch service offline"))
    }

    /// An episode the server marks in progress (watched elsewhere) shows as in
    /// progress even without a local progress row.
    @MainActor
    func testEpisodeCardsShowTheServersInProgressState() throws {
        var watch = F.seriesWatch
        watch.progress = [:]
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: F.seriesItem, record: F.seriesRecord(), watch: watch,
                                                          readiness: F.online))
        let episodes = try XCTUnwrap(plan.content.rails.first { $0.kind == .episodes })
        let third = try XCTUnwrap(episodes.items.first { $0.id == F.episodeKey(1, 3) })
        XCTAssertEqual(third.badge, watchBadge(watched: 0, total: 1, inProgress: 1))
    }

    @MainActor
    func testIdenticalActionLabelsCannotRetargetAnEarlierWatchTap() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        let model = harness.model(F.movieItem)
        await model.load()
        let action = try XCTUnwrap(model.actions.layout.watchToggle)
        var stale = model.actions
        // Rust projects the same facts for these items. Only the reviewed
        // host target distinguishes the old tap from the current one.
        stale.watchTarget = .media(F.episodeKey(1, 2), kind: .episode)
        await model.activate(action, in: stale)
        XCTAssertTrue(harness.watch.performed.isEmpty)
        await model.activate(action, in: model.actions)
        XCTAssertEqual(harness.watch.performed.map(\.target), [.media(F.movieKey, kind: .movie)])
    }

    @MainActor
    func testAnEarlierReadCannotReinstateTheReviewedRevisionAfterAWriteSettles() async throws {
        for startReadFirst in [true, false] {
            let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh),
                                         .loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
            let gated = DetailGatedWatch(F.movieInProgress)
            let services = DetailServices(records: harness.records, watch: gated, playback: harness.playback,
                                          navigator: harness.navigator, readiness: harness.readiness, clock: FixedClock())
            let model = DetailPageModel(item: F.movieItem, services: services)
            await model.load()
            let mark = try XCTUnwrap(model.actions.layout.watchToggle)
            let shown = model.actions
            gated.holdNextRead = true
            var read: Task<Void, Never>?
            if startReadFirst {
                read = Task { await model.load() }
                for _ in 0..<1_000 where !gated.readWaiting { await Task.yield() }
            }
            let write = Task { await model.activate(mark, in: shown) }
            for _ in 0..<1_000 where !gated.isWaiting { await Task.yield() }
            XCTAssertTrue(gated.isWaiting)
            if !startReadFirst {
                read = Task { await model.load() }
                for _ in 0..<1_000 where !gated.readWaiting { await Task.yield() }
            }
            XCTAssertTrue(gated.readWaiting)
            var watched = F.movieInProgress
            watched.progress[F.movieKey]?.completed = true
            gated.settle(with: watched)
            await write.value
            gated.releaseRead()
            await read?.value
            XCTAssertEqual(model.actions.layout.watchToggle?.kind, .markUnwatched)
            XCTAssertEqual(model.actions.layout.watchToggle?.isEnabled, true)
        }
    }

    /// A watch write's settled state applies even when a record reload ran
    /// (and failed) while it was in flight, so the page never stays "Updating…".
    @MainActor
    func testAWatchWriteSettlesThroughARecordReload() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh), .failed(message: "Offline")],
                                    watch: F.movieInProgress)
        let gated = DetailGatedWatch(F.movieInProgress)
        let services = DetailServices(records: harness.records, watch: gated, playback: harness.playback,
                                      navigator: harness.navigator, readiness: harness.readiness, clock: FixedClock())
        let model = DetailPageModel(item: F.movieItem, services: services)
        await model.load()
        let mark = try XCTUnwrap(model.actions.layout.watchToggle)
        let shown = model.actions
        let write = Task { await model.activate(mark, in: shown) }
        for _ in 0..<1_000 where !gated.isWaiting { await Task.yield() }
        XCTAssertTrue(gated.isWaiting)
        XCTAssertEqual(model.actions.layout.watchToggle?.label.en, "Updating…")

        await model.load()
        XCTAssertEqual(model.actions.layout.watchToggle?.label.en, "Updating…", "The write still holds further writes")
        var watched = F.movieInProgress
        watched.progress[F.movieKey]?.completed = true
        gated.settle(with: watched)
        await write.value
        XCTAssertEqual(model.actions.layout.watchToggle?.kind, .markUnwatched)
        XCTAssertEqual(model.actions.layout.watchToggle?.isEnabled, true)
    }

    private func media(_ target: PlayTarget?) -> MediaKey? {
        guard case .media(let media, _)? = target else { return nil }
        return media
    }

    private func progress(_ playback: PlaybackFacts) -> EpisodeProgress? {
        guard case .episodes(_, _, _, _, _, let progress) = playback else { return nil }
        return progress
    }
}

/// A watch source whose write waits until the test settles it.
@MainActor
final class DetailGatedWatch: DetailWatchSource {
    private var current: DetailWatchSnapshot
    private var pending: CheckedContinuation<DetailWatchSnapshot, Never>?

    init(_ current: DetailWatchSnapshot) {
        self.current = current
    }

    var isWaiting: Bool { pending != nil }

    var holdNextRead = false
    private var heldRead: CheckedContinuation<Void, Never>?
    var readWaiting: Bool { heldRead != nil }

    func snapshot(for record: DetailRecord) async -> DetailWatchSnapshot {
        let snapshot = current
        if holdNextRead {
            holdNextRead = false
            await withCheckedContinuation { heldRead = $0 }
        }
        return snapshot
    }

    func releaseRead() {
        holdNextRead = false
        heldRead?.resume()
        heldRead = nil
    }

    func perform(_ command: WatchCommand, on target: DetailWatchTarget, for record: DetailRecord) async -> DetailWatchSnapshot {
        await withCheckedContinuation { continuation in
            pending = continuation
        }
    }

    func settle(with snapshot: DetailWatchSnapshot) {
        current = snapshot
        pending?.resume(returning: snapshot)
        pending = nil
    }
}
