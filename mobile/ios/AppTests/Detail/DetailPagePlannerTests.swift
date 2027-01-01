import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Records and watch knowledge mapped into Rust's detail facts (D10-D13), and
/// what the shared projection then renders for them.
final class DetailPagePlannerTests: XCTestCase {
    private typealias F = DetailFixtures

    @MainActor
    func testBackgroundSyncKeepsCachedDetailsQuietWithoutHidingWatchOrRefreshFailures() {
        var input = DetailPlanInput(item: F.movieItem, record: .movie(F.movie), watch: F.movieInProgress, readiness: F.online)
        for freshness in [DetailFreshness.syncing, .fresh, .syncing] {
            input.freshness = freshness
            XCTAssertTrue(DetailPagePlanner.plan(input).content.notices.isEmpty)
        }
        input.watch.writeNotice = "Watch change unconfirmed"
        XCTAssertEqual(DetailPagePlanner.plan(input).content.notices.map(\.id), ["watch-write"])
        input.freshness = .failed(message: "No response")
        let notices = DetailPagePlanner.plan(input).content.notices
        XCTAssertEqual(notices.map(\.id), ["watch-write", "freshness"])
        XCTAssertTrue(notices.allSatisfy(\.retriesDetails))
    }

    @MainActor
    func testResumableMovieProjectsResumeStartOverAndTheItemNote() throws {
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: F.movieItem, record: .movie(F.movie), watch: F.movieInProgress,
                                                          readiness: F.online, canSave: true))
        let view = detailPageView(facts: plan.facts)
        XCTAssertEqual(view.actions.map(\.label.en),
                       ["Resume · 12:34", "Start over", "Save to collection", "Clear progress", "Mark watched"])
        XCTAssertEqual(view.itemNote?.copy.en, "Resume from 12:34 (20% watched) or start over.")
        let layout = DetailActionLayout(actions: view.actions)
        XCTAssertEqual(layout.primary?.kind, .resume)
        XCTAssertEqual(layout.save?.kind, .saveToCollection)
        XCTAssertEqual(layout.watchToggle?.kind, .markWatched)
        XCTAssertEqual(layout.overflow.map(\.kind), [.startOver, .clearProgress])
        let row = ProgressRow(positionMs: 754_000, durationMs: 3_600_000, completed: false, pendingMutation: false)
        XCTAssertEqual(plan.targets.item?.target, .media(media: F.movieKey, progress: .recorded(row: row)))
        XCTAssertEqual(plan.watchTarget, .media(F.movieKey, kind: .movie))
        XCTAssertEqual(plan.content.hero, DetailHero(backdrop: F.movieBackdrop, poster: F.moviePoster, posterIsStill: false))
        XCTAssertEqual(plan.content.metadata.map(\.label), ["2024", "112 min", "PG-13", "★ 7.4"])
        XCTAssertEqual(plan.content.rails.map(\.kind), [.cast, .crew])
        XCTAssertEqual(plan.content.rails.first?.items.map(\.title), ["Ada Stone"])
    }

    @MainActor
    func testOfflineDisablesStartsSaveAndWatchWritesWithTheConnectionMessage() {
        let offline = Readiness(networkActions: false, networkMessage: "No connection to Ferrex", substrate: true)
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: F.movieItem, record: .movie(F.movie), watch: F.movieInProgress,
                                                          readiness: offline, canSave: true))
        let view = detailPageView(facts: plan.facts)
        XCTAssertEqual(view.actions.count, 5)
        XCTAssertEqual(view.actions.map(\.disabledReason), Array(repeating: "No connection to Ferrex", count: 5))
    }

    @MainActor
    func testSeriesResumesTheServerNextUpAndSelectsItsSeason() throws {
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: F.seriesItem, record: F.seriesRecord(), watch: F.seriesWatch,
                                                          readiness: F.online))
        let row = ProgressRow(positionMs: 600_000, durationMs: 2_400_000, completed: false, pendingMutation: false)
        XCTAssertEqual(plan.facts.playback, .episodes(next: .recorded(row: row), nextIsFirst: false, hasFirst: true,
                                                      serverResume: true, completed: false, progress: .ready))
        let view = detailPageView(facts: plan.facts)
        XCTAssertEqual(view.actions.map(\.label.en), ["Resume · 10:00", "Start series over"])
        XCTAssertEqual(plan.targets.next?.target, .media(media: F.episodeKey(1, 3), progress: .recorded(row: row)))
        XCTAssertEqual(plan.targets.next?.coordinates, DetailEpisodeCoordinates(season: 1, episode: 3))
        XCTAssertEqual(plan.targets.first?.target, .media(media: F.episodeKey(1, 1), progress: .recorded(
            row: ProgressRow(positionMs: 0, durationMs: nil, completed: true, pendingMutation: false))))
        XCTAssertEqual(plan.watchTarget, .series(F.seriesKey))

        let selector = try XCTUnwrap(plan.content.seasons)
        XCTAssertEqual(selector.seasons.map(\.label), ["Season 1", "Season 2", "Specials"], "Specials sort last")
        XCTAssertEqual(selector.seasons.map(\.badge), ["2 of 3 watched", nil, nil])
        XCTAssertEqual(selector.selected, F.season1Key, "The next episode's season is selected")
        XCTAssertEqual(detailPageView(facts: selector.facts).actions.map(\.label.en), ["Resume · 10:00", "Start season over"])
        XCTAssertEqual(selector.targets.first?.target, plan.targets.first?.target)
        XCTAssertEqual(selector.watchTarget, .season(F.season1Key, series: F.seriesKey))

        let episodes = try XCTUnwrap(plan.content.rails.first { $0.kind == .episodes })
        XCTAssertEqual(episodes.items.map(\.title), ["S1 E1: Chapter 1", "S1 E2: Chapter 2", "S1 E3: Chapter 3"])
        XCTAssertEqual(episodes.items.map(\.badge), ["Watched", "Watched", "In progress"])
        XCTAssertEqual(episodes.items.map(\.playLabel), ["Play S1 E1", "Play S1 E2", "Resume S1 E3 · 10:00"])
        XCTAssertEqual(episodes.items.map(\.selected), [false, false, true])
        XCTAssertEqual(plan.content.rails.map(\.kind), [.seasons, .episodes, .cast, .guestCast, .crew])
        XCTAssertEqual(plan.content.aggregateWatch?.message, "2 of 5 watched · 1 in progress")
    }

    @MainActor
    func testStoredSelectionPicksTheSeasonAndItsNextEpisodePlays() throws {
        let selection = SeriesSelection(season: F.season2Key, episode: nil)
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: F.seriesItem, record: F.seriesRecord(), watch: F.seriesWatch,
                                                          readiness: F.online, selection: selection))
        let selector = try XCTUnwrap(plan.content.seasons)
        XCTAssertEqual(selector.selected, F.season2Key)
        XCTAssertEqual(selector.targets.next?.target, .media(media: F.episodeKey(2, 1), progress: .absent))
        XCTAssertEqual(detailPageView(facts: selector.facts).actions.map(\.label.en), ["Play"])
        let episodes = try XCTUnwrap(plan.content.rails.first { $0.kind == .episodes })
        XCTAssertEqual(episodes.items.map(\.id), [F.episodeKey(2, 1), F.episodeKey(2, 2)])
    }

    @MainActor
    func testSeasonPlayWaitsForProgressThenPlaysFromTheBeginningWhenUnreadable() {
        let record = DetailRecord.season(DetailSeason(id: F.season1Key, number: 1, title: "Season 1"),
                                         series: F.series(tmdb: nil), episodes: F.seasonOneEpisodes)
        let seasonItem = ItemKey(kind: .season, media: F.season1Key, series: F.seriesKey, library: nil)

        let loading = DetailPagePlanner.plan(DetailPlanInput(item: seasonItem, record: record,
                                                             watch: DetailWatchSnapshot(availability: .loading),
                                                             readiness: F.online))
        let waiting = detailPageView(facts: loading.facts)
        XCTAssertEqual(waiting.actions.map(\.label.en), ["Checking watch progress…"])
        XCTAssertEqual(waiting.actions.first?.disabledReason, "Season progress has not been confirmed yet.")

        let failed = DetailPagePlanner.plan(DetailPlanInput(
            item: seasonItem, record: record, watch: DetailWatchSnapshot(availability: .unavailable(message: "Watch service offline")),
            readiness: F.online))
        let fallback = detailPageView(facts: failed.facts)
        XCTAssertEqual(fallback.actions.map(\.label.en), ["Play from beginning", "Retry watch state"])
        XCTAssertEqual(fallback.status?.en, "Watch service offline")
        XCTAssertEqual(failed.targets.first?.target, .media(media: F.episodeKey(1, 1), progress: .unread))
        XCTAssertEqual(failed.content.parents.map(\.label), ["Series: Northern Line"])
        XCTAssertEqual(DetailActionLayout(actions: fallback.actions).retries.map(\.kind), [.retryWatch])
    }

    @MainActor
    func testEpisodeOffersSharedParentControlsAndSiblingNavigation() throws {
        let current = F.episode(1, 2)
        let record = DetailRecord.episode(current, series: F.series(), siblings: F.seasonOneEpisodes + [F.episode(2, 1)])
        let item = ItemKey(kind: .episode, media: current.id, series: F.seriesKey, library: nil)
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: item, record: record, watch: F.seriesWatch, readiness: F.online))

        XCTAssertEqual(plan.content.parents.map(\.label), ["Series: Northern Line", "Season 1"])
        let selection = SeriesSelection(season: F.season1Key, episode: current.id)
        XCTAssertEqual(plan.content.parents.map(\.selection), [selection, selection])
        XCTAssertEqual(plan.content.subtitle, "Northern Line • S1 E2")
        XCTAssertTrue(plan.content.hero.posterIsStill)
        XCTAssertEqual(plan.content.hero.poster, current.still)

        let siblings = try XCTUnwrap(plan.content.rails.first)
        XCTAssertEqual(siblings.kind, .siblingEpisodes)
        XCTAssertEqual(siblings.title, "More from Season 1")
        XCTAssertEqual(siblings.items.map(\.selected), [false, true, false])
        let seriesItem = ItemKey(kind: .series, media: F.seriesKey, series: nil, library: nil)
        XCTAssertEqual(siblings.items.last?.destination, .sibling(DetailEpisodeLink(
            item: ItemKey(kind: .episode, media: F.episodeKey(1, 3), series: F.seriesKey, library: nil),
            series: seriesItem, selection: SeriesSelection(season: F.season1Key, episode: F.episodeKey(1, 3)))))

        // A completed episode per the series record plays again from the beginning.
        let view = detailPageView(facts: plan.facts)
        XCTAssertEqual(view.actions.first?.label.en, "Play again")
        XCTAssertEqual(view.actions.first?.effect, .play(subject: .item, start: .fromBeginning, mpv: false))
    }

    @MainActor
    func testMissingRecordsKeepOnlyBackAndRetryDetails() {
        var input = DetailPlanInput(item: F.movieItem, record: .missing(title: "Gone", message: " "), readiness: F.online,
                                    recovery: [.changeServer, .diagnostics])
        let missing = DetailPagePlanner.plan(input)
        let view = detailPageView(facts: missing.facts)
        XCTAssertEqual(view.actions, [])
        XCTAssertEqual(view.recovery.map(\.label.en), ["Back", "Retry details"])
        XCTAssertEqual(missing.content.missingMessage, "This item is unavailable. Retry details or go back.")
        XCTAssertEqual(missing.content.subtitle, "Movie")

        input.record = .movie(F.movie)
        let movie = detailPageView(facts: DetailPagePlanner.plan(input).facts)
        XCTAssertEqual(movie.recovery.map(\.label.en),
                       ["Back", "Retry cache sync", "Change server", "Diagnostics / Export diagnostics"])
    }

    @MainActor
    func testIdentitiesAreCanonicalBeforeCrossingIntoRust() {
        var upper = F.movie
        upper.id = "00000000-0000-4000-8000-0000000000AB"
        let canonical = "00000000-0000-4000-8000-0000000000ab"
        let progress = DetailProgress(positionSeconds: 754, durationSeconds: 3600)
        let plan = DetailPagePlanner.plan(DetailPlanInput(
            item: F.movieItem, record: .movie(upper),
            watch: DetailWatchSnapshot(availability: .ready, progress: [canonical: progress]), readiness: F.online))
        XCTAssertEqual(plan.targets.item?.target, .media(media: canonical, progress: progress.fact))
        XCTAssertEqual(plan.watchTarget, .media(canonical, kind: .movie))

        var opaque = F.movie
        opaque.id = "movie-42"
        let unkeyed = DetailPagePlanner.plan(DetailPlanInput(item: F.movieItem, record: .movie(opaque), readiness: F.online))
        XCTAssertNil(unkeyed.targets.item, "An identity that is not a UUID never reaches the player")
        XCTAssertNil(unkeyed.watchTarget)
        XCTAssertEqual(detailPageView(facts: unkeyed.facts).actions.first?.disabledReason,
                       "Playback is unavailable because this movie does not have a playable file in the cache.")
    }
}
