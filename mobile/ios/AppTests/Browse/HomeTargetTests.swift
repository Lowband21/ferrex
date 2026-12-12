import XCTest
import FerrexPresentationCore
@testable import FerrexClient

@MainActor
private final class TargetFeed: HomeTargetSource {
    var rows: [HomeFeedRow] = []
    var reads = 0
    var requests: [[HomeTarget]] = []
    var paused = false
    var cancelled = false
    var failures = 0
    var answers: [HomeTarget: BrowseDetailRoute] = [:]
    var waiting: [CheckedContinuation<Void, Never>] = []

    func home() async -> HomeFeedOutcome {
        reads += 1
        return .ready(HomeSnapshot(rows: rows))
    }

    func resolveTargets(_ targets: [HomeTarget]) async throws -> [BrowseDetailRoute?] {
        requests.append(targets)
        let reply = targets.map { answers[$0] }
        if paused { await withCheckedContinuation { waiting.append($0) } }
        if cancelled { throw CancellationError() }
        if failures > 0 {
            failures -= 1
            throw Failure.offline
        }
        return reply
    }

    private enum Failure: Error { case offline }
}

final class HomeTargetTests: XCTestCase {
    private static func item(_ id: String, _ media: BrowseMediaRef, next: BrowseMediaRef? = nil) -> HomeFeedItem {
        HomeFeedItem(id: id, media: media, title: "Title \(id)", subtitle: "Caption",
                     watch: HomeWatch(state: .inProgress, progress: 0.42),
                     playback: next.map { HomePlayback(target: $0, hint: .nextEpisode) })
    }

    private static func row(_ key: String, _ items: [HomeFeedItem], _ kind: HomeRowKind = .collection) -> HomeFeedRow {
        HomeFeedRow(key: key, kind: kind, title: key, position: 0, state: .ready, items: items)
    }

    @MainActor
    private func load(_ feed: TargetFeed) async -> HomeFeedModel {
        let model = HomeFeedModel(feed: feed, coalesce: { await Task.yield() })
        model.bind(BrowseFixture.authority())
        await model.loadIfNeeded()
        return model
    }

    @MainActor
    func testVisibilityBatchesAcrossShelvesAndKeepsTheActualEpisodeAction() async throws {
        let feed = TargetFeed()
        let series = BrowseMediaRef(kind: .series, media: BrowseFixture.id(1), library: nil)
        let episode = BrowseMediaRef(kind: .episode, media: BrowseFixture.id(2), library: nil)
        // The same UUID in two types must not alias.
        let movie = BrowseMediaRef(kind: .movie, media: series.media, library: nil)
        let other = BrowseMediaRef(kind: .movie, media: BrowseFixture.id(3), library: nil)
        let next = Self.item("same", series, next: episode)
        feed.rows = [
            Self.row("continue", [next], .continueWatching),
            Self.row("picks", [next, Self.item("movie", movie), Self.item("other", other)]),
            Self.row("again", [Self.item("also", episode)]),
        ]
        let episodeRoute = BrowseDetailRoute(kind: .episode, media: episode.media, series: series.media,
                                             library: BrowseFixture.shows.id)
        let seriesRoute = BrowseDetailRoute(kind: .series, media: series.media, library: BrowseFixture.shows.id)
        let movieRoute = BrowseDetailRoute(kind: .movie, media: movie.media, library: BrowseFixture.movies.id)
        feed.answers = [HomeTarget(episode): episodeRoute, HomeTarget(series): seriesRoute, HomeTarget(movie): movieRoute]
        let model = await load(feed)
        XCTAssertTrue(feed.requests.isEmpty)
        let before = model.presentation
        model.setVisible(true, row: "continue", card: "same")
        model.setVisible(true, row: "picks", card: "same")
        model.setVisible(true, row: "picks", card: "movie")
        model.setVisible(true, row: "picks", card: "movie")
        let updated = await BrowseFixture.settle { model.route(row: "continue", card: "same") != nil }
        XCTAssertTrue(updated)
        XCTAssertEqual(feed.requests, [[HomeTarget(episode), HomeTarget(series), HomeTarget(movie)]])
        XCTAssertEqual(model.route(row: "continue", card: "same"), episodeRoute)
        XCTAssertEqual(model.route(row: "picks", card: "same"), seriesRoute)
        XCTAssertEqual(model.route(row: "picks", card: "movie"), movieRoute)
        XCTAssertEqual(model.route(row: "again", card: "also"), episodeRoute, "Update off-screen duplicates too")
        XCTAssertEqual(model.playRequest(row: "continue", card: "same"),
                       BrowsePlayRequest(route: episodeRoute, hint: .nextEpisode, source: .homeContinueWatching))
        XCTAssertEqual(model.playRequest(row: "picks", card: "same"),
                       BrowsePlayRequest(route: episodeRoute, hint: .nextEpisode, source: .homeShelf))
        XCTAssertEqual(model.presentation.rows.map(\.id), before.rows.map(\.id))
        XCTAssertEqual(model.presentation.rows.map { $0.cards.map(\.id) }, before.rows.map { $0.cards.map(\.id) })
        let card = try XCTUnwrap(model.presentation.rows.first { $0.key == "continue" }?.cards.first)
        XCTAssertNil(card.poster)
        XCTAssertEqual(card.subtitle, "Caption")
        XCTAssertEqual(card.progress, 0.42)
        XCTAssertEqual(model.presentation.rows.last?.cards.last, before.rows.last?.cards.last)
        XCTAssertEqual(feed.reads, 1)
    }

    @MainActor
    func testBoundsRequestsAndRemembersUnavailableUntilRefresh() async throws {
        let feed = TargetFeed()
        let items = (0..<123).map { index in
            Self.item("card-\(index)", BrowseMediaRef(kind: .movie, media: BrowseFixture.id(index), library: nil))
        }
        feed.rows = [Self.row("one", items), Self.row("two", items)]
        let model = await load(feed)
        for row in feed.rows {
            for item in items { model.setVisible(true, row: row.key, card: item.id) }
        }
        let done = await BrowseFixture.settle { model.presentation.rows.last?.cards.last?.availability == .unavailable }
        XCTAssertTrue(done)
        for _ in 0..<5 {
            model.setVisible(false, row: "one", card: "card-1")
            model.setVisible(true, row: "one", card: "card-1")
            await model.loadIfNeeded()
            await Task.yield()
        }
        XCTAssertEqual(feed.requests.map(\.count), [50, 50, 23])
        XCTAssertEqual(Set(feed.requests.flatMap { $0 }).count, 123)
        XCTAssertEqual(feed.reads, 1)
        XCTAssertNil(model.route(row: "one", card: "card-1"))
    }

    @MainActor
    func testCancellationAndSupersededWorkCannotPublishEvenWhenTheSourceIgnoresCancellation() async throws {
        let feed = TargetFeed()
        let movie = BrowseMediaRef(kind: .movie, media: BrowseFixture.id(1), library: nil)
        feed.rows = [Self.row("one", [Self.item("card", movie)])]
        feed.answers[HomeTarget(movie)] = BrowseDetailRoute(kind: .movie, media: movie.media, library: BrowseFixture.movies.id)
        feed.paused = true
        let model = await load(feed)
        model.setVisible(true, row: "one", card: "card")
        let held = await BrowseFixture.settle { feed.waiting.count == 1 }
        XCTAssertTrue(held)
        model.setVisible(false, row: "one", card: "card")
        model.setVisible(true, row: "one", card: "card")
        let second = await BrowseFixture.settle { feed.waiting.count == 2 }
        XCTAssertTrue(second)
        feed.paused = false
        feed.answers = [:]
        await model.refresh()
        let replaced = await BrowseFixture.settle { model.presentation.rows.first?.cards.first?.availability == .unavailable }
        XCTAssertTrue(replaced)
        for pending in feed.waiting { pending.resume() }
        await Task.yield()
        XCTAssertNil(model.route(row: "one", card: "card"))
        XCTAssertEqual(feed.requests.count, 3)
        XCTAssertEqual(feed.reads, 2)
    }

    @MainActor
    func testOfflineRequiresAnExplicitRetryAndAMissingParentNeverOpens() async throws {
        let feed = TargetFeed()
        let ref = BrowseMediaRef(kind: .episode, media: BrowseFixture.id(2), library: nil)
        feed.rows = [Self.row("one", [Self.item("card", ref)])]
        feed.failures = 1
        feed.answers[HomeTarget(ref)] = BrowseDetailRoute(kind: .episode, media: ref.media, library: BrowseFixture.shows.id)
        let model = await load(feed)
        model.setVisible(true, row: "one", card: "card")
        let failed = await BrowseFixture.settle { model.presentation.rows.first?.cards.first?.availability == .retryable }
        XCTAssertTrue(failed)
        for _ in 0..<5 {
            await model.loadIfNeeded()
            await Task.yield()
        }
        XCTAssertEqual(feed.requests.count, 1)
        model.retryDetails(row: "one", card: "card", target: HomeTarget(ref))
        let retried = await BrowseFixture.settle { model.presentation.rows.first?.cards.first?.availability == .unavailable }
        XCTAssertTrue(retried)
        XCTAssertNil(model.route(row: "one", card: "card"), "Missing parent")
        XCTAssertEqual(feed.requests.count, 2)
        XCTAssertEqual(feed.reads, 1)
    }

    @MainActor
    func testCancellationIsSilentAndBindingsCannotShareAnswers() async throws {
        let feed = TargetFeed()
        let ref = BrowseMediaRef(kind: .movie, media: BrowseFixture.id(3), library: nil)
        feed.rows = [Self.row("one", [Self.item("card", ref)])]
        let route = BrowseDetailRoute(kind: .movie, media: ref.media, library: BrowseFixture.movies.id)
        feed.answers[HomeTarget(ref)] = route
        feed.cancelled = true
        let model = await load(feed)
        model.setVisible(true, row: "one", card: "card")
        let sent = await BrowseFixture.settle { feed.requests.count == 1 }
        XCTAssertTrue(sent)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(model.presentation.rows.first?.cards.first?.availability, .checking)
        XCTAssertEqual(feed.requests.count, 1)

        feed.cancelled = false
        await model.loadIfNeeded()
        let arrived = await BrowseFixture.settle { model.route(row: "one", card: "card") == route }
        XCTAssertTrue(arrived)
        XCTAssertEqual(feed.reads, 1)
        for authority in [BrowseFixture.authority(epoch: 2), BrowseFixture.authority(server: "another"),
                          BrowseFixture.authority(account: "another")] {
            model.bind(authority)
            XCTAssertTrue(model.presentation.rows.isEmpty)
            await model.loadIfNeeded()
            XCTAssertNil(model.route(row: "one", card: "card"))
            model.setVisible(true, row: "one", card: "card")
            let placed = await BrowseFixture.settle { model.route(row: "one", card: "card") == route }
            XCTAssertTrue(placed)
        }
        model.forget()
        XCTAssertNil(model.route(row: "one", card: "card"))
        XCTAssertTrue(model.presentation.rows.isEmpty)
    }
}
