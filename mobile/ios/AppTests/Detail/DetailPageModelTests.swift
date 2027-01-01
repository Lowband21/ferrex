import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// A page visit end to end on fakes: load, Rust's rendered actions, taps
/// through the handle, and the seams each effect reaches.
final class DetailPageModelTests: XCTestCase {
    private typealias F = DetailFixtures

    @MainActor
    func testStoryUsesTheCurrentResumeAndNeverChangesOrdinaryPlayOrWatchState() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        let model = harness.model(F.movieItem)
        await model.load()
        let shortcut = try XCTUnwrap(model.catchUp)
        XCTAssertNil(shortcut.blocker)
        harness.playback.supportsStory = false
        let hidden = await model.canOfferStory(in: shortcut.shown)
        XCTAssertFalse(hidden)
        harness.playback.supportsStory = true
        let offered = await model.canOfferStory(in: shortcut.shown)
        XCTAssertTrue(offered)
        let stale = await model.canOfferStory(in: .none)
        XCTAssertFalse(stale)
        XCTAssertTrue(harness.playback.requests.isEmpty)
        harness.playback.catchUpBlocker = "Watching together"
        await model.openStory(in: shortcut.shown)
        XCTAssertTrue(harness.playback.requests.isEmpty)
        harness.playback.catchUpBlocker = nil
        await model.openStory(in: shortcut.shown)
        let ordinary = try XCTUnwrap(shortcut.shown.layout.primary)
        await model.activate(ordinary, in: shortcut.shown)
        var first = try XCTUnwrap(harness.playback.requests.first)
        XCTAssertEqual(first.start, .at(seconds: 754))
        XCTAssertTrue(first.catchUp)
        first.catchUp = false
        XCTAssertEqual(first, harness.playback.requests.last)
        XCTAssertTrue(harness.watch.performed.isEmpty)
        harness.readiness.readiness = Readiness(networkActions: false, networkMessage: nil, substrate: true)
        model.refresh()
        await model.openStory(in: shortcut.shown)
        XCTAssertEqual(harness.playback.requests.count, 2)
    }

    @MainActor
    func testExplicitEpisodeCanOfferAPrivateRecapBeforeAnyHistoryExists() async throws {
        let current = F.episode(1, 3)
        let item = ItemKey(kind: .episode, media: current.id, series: F.seriesKey, library: nil)
        let harness = DetailHarness([.loaded(.episode(current, series: F.series(), siblings: F.seasonOneEpisodes),
                                             freshness: .fresh)], watch: DetailWatchSnapshot(availability: .ready))
        let model = harness.model(item)
        await model.load()
        let choice = try XCTUnwrap(model.catchUp)
        await model.openStory(in: choice.shown)
        let start = try XCTUnwrap(harness.playback.requests.first)
        XCTAssertTrue(start.catchUp)
        XCTAssertEqual(start.subject.media, current.id)
        XCTAssertTrue(harness.watch.performed.isEmpty)

        let unavailable = [F.episode(1, 1, playable: false), F.episode(0, 1), current, F.episode(1, 4)]
        let empty = DetailHarness([.loaded(.episode(current, series: F.series(), siblings: unavailable),
                                           freshness: .fresh)], watch: DetailWatchSnapshot(availability: .ready)).model(item)
        await empty.load()
        XCTAssertNil(empty.catchUp)

        var premiere = F.episode(2, 1)
        premiere.hasEarlierSeasonForStory = true
        let next = DetailHarness([.loaded(.episode(premiere, series: F.series(), siblings: [premiere]),
                                          freshness: .fresh)], watch: DetailWatchSnapshot(availability: .ready))
        let page = next.model(ItemKey(kind: .episode, media: premiere.id, series: F.seriesKey, library: nil))
        await page.load()
        XCTAssertNotNil(page.catchUp)
    }

    @MainActor
    func testStoryOffersTheReturningSeriesEpisodeAndSkipsAFirstPlay() async throws {
        var returning = F.seriesWatch
        returning.progress = [:]
        returning.series?.episodes[F.episodeKey(1, 3)] = .unwatched
        returning.series?.nextUp?.resumes = false
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: returning)
        let model = harness.model(F.seriesItem)
        await model.load()
        let shortcut = try XCTUnwrap(model.catchUp)
        XCTAssertTrue(shortcut.hint.contains("S1 E3"))
        await model.openStory(in: shortcut.shown)
        let request = try XCTUnwrap(harness.playback.requests.first)
        XCTAssertEqual(request.subject.media, F.episodeKey(1, 3))
        XCTAssertEqual(request.start, .saved)
        XCTAssertTrue(request.catchUp)
        XCTAssertTrue(harness.watch.performed.isEmpty)

        let fresh = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)],
                                  watch: DetailWatchSnapshot(availability: .ready)).model(F.seriesItem)
        await fresh.load()
        XCTAssertNil(fresh.catchUp)
        let firstMovie = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)],
                                       watch: DetailWatchSnapshot(availability: .ready)).model(F.movieItem)
        await firstMovie.load()
        XCTAssertNil(firstMovie.catchUp)
    }

    @MainActor
    func testLoadedMovieRendersRustActionsAndResumeStartsTheTypedRequest() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress, offersSave: true)
        let model = harness.model(F.movieItem)
        await model.load()
        XCTAssertEqual(model.phase, .ready)
        XCTAssertEqual(model.content?.title, "The Long Walk")
        let layout = model.actions.layout
        XCTAssertEqual(layout.primary?.label.en, "Resume · 12:34")
        XCTAssertEqual(layout.save?.label.en, "Save to collection")
        XCTAssertEqual(layout.watchToggle?.label.en, "Mark watched")
        XCTAssertEqual(layout.overflow.map(\.label.en), ["Start over", "Clear progress"])
        XCTAssertEqual(model.watchSummary?.message, "Resume from 12:34 (20% watched) or start over.")
        XCTAssertEqual(model.watchSummary?.progress ?? 0, 754.0 / 3600.0, accuracy: 0.0001)
        XCTAssertEqual(model.rails.map(\.kind), [.cast, .crew])
        XCTAssertEqual(harness.watch.reads, 1)

        let primary = try XCTUnwrap(layout.primary)
        await model.activate(primary, shownAt: model.actions.revision)
        let row = ProgressRow(positionMs: 754_000, durationMs: 3_600_000, completed: false, pendingMutation: false)
        XCTAssertEqual(harness.playback.requests, [
            DetailPlayRequest(target: .media(media: F.movieKey, progress: .recorded(row: row)),
                              subject: DetailPlaybackSubject(media: F.movieKey, kind: .movie, library: nil,
                                                             file: F.file(F.movieFileKey, "The Long Walk.mkv")),
                              start: .at(seconds: 754), mpv: false, caller: harness.navigator.caller, title: "The Long Walk"),
        ])

        let save = try XCTUnwrap(model.actions.layout.save)
        await model.activate(save, shownAt: model.actions.revision)
        XCTAssertEqual(harness.saving.opened, [F.movieItem])
    }

    @MainActor
    func testTheServerSaysWhichSourcePlaysTheTitleAndNoAnswerChangesNothing() async {
        let north = PlaysFrom(words: "From North TV"), away = PlaysFrom(words: "North TV does not answer", isAway: true)
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        harness.records.sources = [north, nil, away, PlaysFrom()]
        let model = harness.model(F.movieItem)
        XCTAssertNil(model.playsFrom)
        for expected in [north, north, away, PlaysFrom()] {
            await model.load()
            XCTAssertEqual(model.playsFrom, expected)
        }
        XCTAssertEqual(harness.records.asked, Array(repeating: F.movieItem, count: 4))

        let gone = DetailHarness([.loaded(.missing(title: "Gone", message: ""), freshness: .fresh)])
        await gone.model(F.movieItem).load()
        XCTAssertEqual(gone.records.asked, [], "Nobody asks about a title that is gone")
    }

    @MainActor
    func testATapRenderedFromAnEarlierRevisionDoesNothing() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        let model = harness.model(F.movieItem)
        await model.load()
        let rendered = model.actions
        let resume = try XCTUnwrap(rendered.layout.primary)

        harness.readiness.readiness = Readiness(networkActions: false, networkMessage: nil, substrate: true)
        model.refresh()
        XCTAssertGreaterThan(model.actions.revision, rendered.revision)
        XCTAssertEqual(model.actions.layout.primary?.disabledReason, "Reconnect before starting playback.")
        XCTAssertFalse(model.canLaunch)
        await model.activate(resume, shownAt: rendered.revision)

        harness.readiness.readiness = F.online
        model.refresh()
        await model.activate(resume, shownAt: rendered.revision)
        XCTAssertEqual(harness.playback.requests, [], "Only a tap on the current view's enabled action starts")
    }

    @MainActor
    func testMarkWatchedShowsUpdatingWhileTheWriteRunsThenTheSettledState() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        var watched = F.movieInProgress
        watched.progress[F.movieKey]?.completed = true
        harness.watch.afterWrite = watched
        let model = harness.model(F.movieItem)
        await model.load()
        harness.watch.probe = { model.actions.layout.watchToggle?.label.en }

        let mark = try XCTUnwrap(model.actions.layout.watchToggle)
        await model.activate(mark, shownAt: model.actions.revision)
        XCTAssertEqual(harness.watch.performed, [PerformedWatch(command: .markWatched, target: .media(F.movieKey, kind: .movie))])
        XCTAssertEqual(harness.watch.probed, ["Updating…"], "Rust's pending copy shows while the write runs")
        XCTAssertEqual(model.actions.layout.watchToggle?.kind, .markUnwatched)
        XCTAssertEqual(model.actions.layout.primary?.label.en, "Play again")
        XCTAssertEqual(model.watchSummary?.message, "Completed. Start over or mark unwatched if this state is wrong.")
    }

    @MainActor
    func testSeriesStartsNameTheirEpisodeAndASeasonChipNavigatesTheSeries() async throws {
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: F.seriesWatch)
        let model = harness.model(F.seriesItem)
        await model.load()
        XCTAssertEqual(model.actions.layout.primary?.label.en, "Resume S1 E3 · 10:00")
        XCTAssertEqual(model.actions.layout.overflow.map(\.label.en), ["Start series over"])
        XCTAssertNil(model.seasonActions.layout.primary)
        XCTAssertEqual(model.seasonActions.layout.overflow.map(\.label.en), ["Start season over"])
        XCTAssertEqual(model.watchSummary?.message, "2 of 5 watched · 1 in progress")
        XCTAssertEqual(model.rails.prefix(2).map(\.kind), [.seasons, .episodes])
        XCTAssertEqual(model.rails.prefix(2).map(\.activation), [.openDetail, .openDetail])
        XCTAssertEqual(model.rails.dropFirst(2).map(\.activation), Array(repeating: .inert, count: 3))

        let primary = try XCTUnwrap(model.actions.layout.primary)
        await model.activate(primary, shownAt: model.actions.revision)
        let startOver = try XCTUnwrap(model.actions.layout.overflow.first)
        await model.activate(startOver, shownAt: model.actions.revision)
        let resumeRow = ProgressRow(positionMs: 600_000, durationMs: 2_400_000, completed: false, pendingMutation: false)
        let watchedRow = ProgressRow(positionMs: 0, durationMs: nil, completed: true, pendingMutation: false)
        XCTAssertEqual(harness.playback.requests.map(\.target), [
            .media(media: F.episodeKey(1, 3), progress: .recorded(row: resumeRow)),
            .media(media: F.episodeKey(1, 1), progress: .recorded(row: watchedRow)),
        ])
        XCTAssertEqual(harness.playback.requests.map(\.start), [.at(seconds: 600), .fromBeginning])

        model.selectSeason(F.season2Key)
        XCTAssertEqual(harness.navigator.calls, [
            .series(F.seriesItem, SeriesSelection(season: F.season2Key, episode: nil), .open, harness.navigator.caller),
        ])
        XCTAssertEqual(model.content?.seasons?.selected, F.season2Key)
        XCTAssertEqual(model.actions.layout.primary, primary)
        XCTAssertNil(model.seasonActions.layout.primary)
        XCTAssertEqual(model.seasonActions.layout.overflow.map(\.label.en), ["Play S2 E1"])
        XCTAssertEqual(model.rails.first { $0.kind == .episodes }?.items.map(\.id), [F.episodeKey(2, 1), F.episodeKey(2, 2)])

        let seasonPlay = try XCTUnwrap(model.seasonActions.layout.overflow.first)
        await model.activateSeason(seasonPlay, shownAt: model.seasonActions.revision)
        XCTAssertEqual(harness.playback.requests.last?.target, .media(media: F.episodeKey(2, 1), progress: .absent))
        XCTAssertEqual(harness.playback.requests.last?.start, .saved)
    }

    /// The season tabs hold the season's own controls: they start over from
    /// that season's first episode and mark that season alone.
    @MainActor
    func testASeasonsOwnControlsActOnThatSeason() async throws {
        var watch = F.seriesWatch
        watch.bulk = true
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: watch)
        let model = harness.model(F.seriesItem)
        await model.load()
        let shown = model.seasonActions
        XCTAssertEqual(model.actions.layout.watchToggle?.label.en, "Mark series watched")
        XCTAssertEqual(model.actions.layout.overflow.map(\.label.en), ["Start series over", "Mark series unwatched"])
        XCTAssertNil(shown.layout.watchToggle)
        XCTAssertEqual(shown.layout.overflow.map(\.label.en), ["Start season over", "Mark season watched", "Mark season unwatched"])

        await model.activateSeason(try XCTUnwrap(shown.layout.overflow.first), in: shown)
        let first = ProgressRow(positionMs: 0, durationMs: nil, completed: true, pendingMutation: false)
        XCTAssertEqual(harness.playback.requests.map(\.target), [.media(media: F.episodeKey(1, 1), progress: .recorded(row: first))])
        XCTAssertEqual(harness.playback.requests.map(\.start), [.fromBeginning])
        await model.activateSeason(try XCTUnwrap(shown.layout.overflow.first { $0.kind == .markWatched }), in: shown)
        XCTAssertEqual(harness.watch.performed, [
            PerformedWatch(command: .markWatched, target: .season(F.season1Key, series: F.seriesKey)),
        ])
    }

    @MainActor
    func testSeasonMenuFollowsTheSelectionEvenWhenTheActionsHaveTheSameRevision() async throws {
        var watch = F.seriesWatch
        watch.bulk = true
        watch.series?.seasons[0] = DetailWatchCounts(watched: 0, total: 2)
        let record = DetailRecord.series(F.series(), seasons: F.seasons, episodes: .available(F.episodes + [F.episode(0, 2)]))
        let harness = DetailHarness([.loaded(record, freshness: .fresh)], watch: watch)
        let model = harness.model(F.seriesItem)
        await model.load()
        model.selectSeason(F.season2Key)
        let previous = model.seasonActions
        model.selectSeason(F.specialsKey)
        let current = model.seasonActions
        XCTAssertEqual(current.revision, previous.revision)
        XCTAssertEqual(model.content?.seasons?.selectedLabel, "Specials")
        XCTAssertEqual(current.layout.overflow.map(\.label.en), ["Play S0 E1", "Mark season watched", "Mark season unwatched"])
        for action in previous.layout.overflow {
            await model.activateSeason(action, in: previous)
        }
        XCTAssertTrue(harness.playback.requests.isEmpty)
        XCTAssertTrue(harness.watch.performed.isEmpty)
        await model.activateSeason(try XCTUnwrap(current.layout.overflow.first), in: current)
        XCTAssertEqual(harness.playback.requests.first?.subject.media, F.episodeKey(0, 1))
        await model.activateSeason(try XCTUnwrap(current.layout.overflow.last), in: current)
        XCTAssertEqual(harness.watch.performed, [
            PerformedWatch(command: .markUnwatched, target: .season(F.specialsKey, series: F.seriesKey)),
        ])
    }

    @MainActor
    func testMissingSeasonProgressOffersOneRetryWhereItIsNeeded() async throws {
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: F.seriesWatch)
        let model = harness.model(F.seriesItem)
        await model.load()
        model.selectSeason(F.specialsKey)
        let shown = model.seasonActions
        XCTAssertTrue(model.actions.layout.retries.isEmpty)
        let retry = try XCTUnwrap(shown.layout.overflow.first { $0.kind == .retryWatch })
        let reads = harness.watch.reads
        harness.watch.current = DetailWatchSnapshot(availability: .unavailable(message: "Watch service offline"))
        await model.activateSeason(retry, in: shown)
        XCTAssertEqual(harness.watch.reads, reads + 1)
        XCTAssertEqual(model.actions.layout.retries.map(\.kind), [.retryWatch])
        XCTAssertFalse(model.seasonActions.layout.all.contains { $0.kind == .retryWatch })
        XCTAssertEqual(model.seasonActions.layout.overflow.map(\.kind), [.playFromBeginning])
    }

    @MainActor
    func testDifferentSeasonResumeRemainsInTheMenu() async throws {
        var watch = F.seriesWatch
        watch.progress[F.episodeKey(2, 1)] = DetailProgress(positionSeconds: 600, durationSeconds: 2400)
        watch.series?.episodes[F.episodeKey(2, 1)] = .inProgress
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: watch)
        let model = harness.model(F.seriesItem)
        await model.load()
        model.selectSeason(F.season2Key)
        XCTAssertEqual(model.actions.layout.primary?.label.en, "Resume S1 E3 · 10:00")
        let shown = model.seasonActions
        XCTAssertEqual(shown.layout.overflow.map(\.label.en), ["Resume S2 E1 · 10:00", "Start season over"])
        await model.activateSeason(try XCTUnwrap(shown.layout.overflow.first), in: shown)
        XCTAssertEqual(harness.playback.requests.first?.subject.media, F.episodeKey(2, 1))
        XCTAssertEqual(harness.playback.requests.first?.start, .at(seconds: 600))
    }

    @MainActor
    func testEpisodeCardsOpenOverTheCallerAndSiblingsReplaceTheEpisode() async throws {
        let series = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: F.seriesWatch)
        let seriesModel = series.model(F.seriesItem)
        await seriesModel.load()
        let rail = try XCTUnwrap(seriesModel.rails.first { $0.kind == .episodes })
        let card = try XCTUnwrap(rail.items.first)
        seriesModel.open(card, in: rail)
        let caller = series.navigator.caller
        let episodeItem = ItemKey(kind: .episode, media: F.episodeKey(1, 1), series: F.seriesKey, library: nil)
        XCTAssertEqual(series.navigator.calls, [
            .series(F.seriesItem, SeriesSelection(season: F.season1Key, episode: F.episodeKey(1, 1)), .open, caller),
            .open(.detail(item: episodeItem), caller),
        ])
        seriesModel.play(card)
        XCTAssertEqual(series.playback.requests.map(\.start), [.saved])
        XCTAssertEqual(series.playback.requests.map(\.title), ["Chapter 1"])

        let current = F.episode(1, 2)
        let item = ItemKey(kind: .episode, media: current.id, series: F.seriesKey, library: nil)
        let episode = DetailHarness([.loaded(.episode(current, series: F.series(), siblings: F.seasonOneEpisodes),
                                             freshness: .fresh)], watch: F.seriesWatch)
        let episodeModel = episode.model(item)
        await episodeModel.load()
        let siblings = try XCTUnwrap(episodeModel.rails.first { $0.kind == .siblingEpisodes })
        XCTAssertEqual(siblings.activation, .openDetail)
        episodeModel.open(try XCTUnwrap(siblings.items.last), in: siblings)
        episodeModel.openParent(try XCTUnwrap(episodeModel.content?.parents.first))
        let token = episode.navigator.caller
        XCTAssertEqual(episode.navigator.calls, [
            .series(F.seriesItem, SeriesSelection(season: F.season1Key, episode: F.episodeKey(1, 3)), .sibling, token),
            .series(F.seriesItem, SeriesSelection(season: F.season1Key, episode: current.id), .parent, token),
        ])
    }

    @MainActor
    func testTheCallerTokenFollowsThisPagesFrameOnly() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        let model = harness.model(F.movieItem)
        await model.load()
        let opened = harness.navigator.caller
        let primary = try XCTUnwrap(model.actions.layout.primary)
        let revisited = CallerToken(frame: opened.frame, visit: opened.visit + 1, epoch: opened.epoch)
        harness.navigator.caller = revisited
        await model.activate(primary, shownAt: model.actions.revision)
        harness.navigator.caller = CallerToken(frame: opened.frame + 5, visit: 1, epoch: opened.epoch)
        await model.activate(primary, shownAt: model.actions.revision)
        XCTAssertEqual(harness.playback.requests.map(\.caller), [revisited, opened],
                       "Another frame on top keeps the page's own token, which Rust drops")
    }

    @MainActor
    func testMissingRecordRetriesDetailsThroughRust() async throws {
        let harness = DetailHarness([.loaded(.missing(title: "Gone", message: "Removed from the library."), freshness: .fresh),
                                     .loaded(.movie(F.movie), freshness: .fresh)])
        harness.recovery.supported = [.retryCache, .diagnostics]
        let model = harness.model(F.movieItem)
        await model.load()
        XCTAssertEqual(model.content?.kind, .missing)
        XCTAssertEqual(model.content?.missingMessage, "Removed from the library.")
        XCTAssertEqual(model.recovery.map(\.label.en), ["Back", "Retry details"])
        XCTAssertEqual(harness.watch.reads, 0, "A missing page reads no watch state")

        let retry = try XCTUnwrap(model.recovery.last)
        await model.activate(retry, shownAt: model.actions.revision)
        XCTAssertEqual(harness.recovery.performed, [.retryCache])
        XCTAssertEqual(harness.records.requested, [F.movieItem, F.movieItem])
        XCTAssertEqual(model.content?.kind, .movie)
        XCTAssertEqual(harness.watch.reads, 1)

        let back = try XCTUnwrap(model.recovery.first)
        XCTAssertEqual(back.kind, .recovery(kind: .back))
        await model.activate(back, shownAt: model.actions.revision)
        XCTAssertEqual(harness.navigator.calls, [.back])
    }

    @MainActor
    func testAFailedFirstLoadFailsThePageAndALaterFailureKeepsTheRecord() async {
        let harness = DetailHarness([
            .failed(message: "Server unreachable"),
            .loaded(.movie(F.movie), freshness: .staleOffline(message: "Showing cached details.")),
            .failed(message: "Still offline"),
        ])
        let model = harness.model(F.movieItem)
        await model.load()
        XCTAssertEqual(model.phase, .failed(message: "Server unreachable"))
        await model.load()
        XCTAssertEqual(model.phase, .ready)
        XCTAssertEqual(model.content?.notices.map(\.title), ["Offline details"])
        await model.load()
        XCTAssertEqual(model.phase, .ready)
        XCTAssertEqual(model.content?.title, "The Long Walk")
        XCTAssertEqual(model.content?.notices.map(\.title), ["Couldn't update details"])
        XCTAssertEqual(model.content?.notices.first?.message, "Still offline")
    }

    @MainActor
    func testOfflineBlocksCardPlayAndInertSectionsDoNotOpen() async throws {
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: F.seriesWatch)
        harness.readiness.readiness = Readiness(networkActions: false, networkMessage: nil, substrate: true)
        let model = harness.model(F.seriesItem)
        await model.load()
        XCTAssertFalse(model.canLaunch)
        XCTAssertEqual(model.actions.layout.primary?.disabledReason, "Reconnect before starting playback.")
        let episodes = try XCTUnwrap(model.rails.first { $0.kind == .episodes })
        let card = try XCTUnwrap(episodes.items.first)
        model.play(card)
        XCTAssertEqual(harness.playback.requests, [])
        var inert = episodes
        inert.activation = .inert
        model.open(card, in: inert)
        XCTAssertEqual(harness.navigator.calls, [])
    }
}
