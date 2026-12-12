import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Control only the shared resolver's scheduling and typed answers. Keep the
/// Home JSON export, session-bound data, FlatBuffers and Detail reads real.
@MainActor
private final class HomeReferences {
    var answers: [ContentId: ContentRoute] = [:]
    var held = false
    var offline = false
    private(set) var requests: [[ContentId]] = []
    private(set) var waiting: [CheckedContinuation<Void, Never>] = []

    func release() {
        let pending = waiting
        waiting = []
        held = false
        for continuation in pending { continuation.resume() }
    }

    func read(_ data: LiveClientData, _ items: [ContentId], _ session: FeatureSession) async throws
        -> [ContentId: ContentRoute] {
        XCTAssertEqual(data.featureSession, session)
        requests.append(items)
        let captured = answers
        if held { await withCheckedContinuation { waiting.append($0) } }
        if offline { throw NativeRequestError.unreachable }
        return captured
    }
}

final class LiveHomeReferenceTests: XCTestCase {
    private let movie = HomeMediaKind.movie.contentId(LibraryFixtures.id(0x101))
    private let episode = HomeMediaKind.episode.contentId(LibraryFixtures.id(0x401))
    private let season = HomeMediaKind.season.contentId(LibraryFixtures.id(0x301))
    private let series = LibraryFixtures.id(0x201)
    private let collection = "collection_000000000000400080000000000000c0"
    private let continuing = "continue_watching"
    private var movieCard: String { "movie:" + movie.mediaId }
    private var showCard: String { "series:" + series }

    @MainActor
    private func load(_ fixture: CorpusDataFixture, _ references: HomeReferences) async -> HomeFeedModel {
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        let feed = LiveHomeFeed(data: fixture.data, lookup: references.read)
        let model = HomeFeedModel(feed: feed, coalesce: { await Task.yield() })
        let identity = CorpusSession.identity()
        fixture.data.follow(.ready(identity))
        model.bind(identity.authority)
        await fixture.data.librariesListed()
        await model.loadIfNeeded()
        return model
    }

    @MainActor
    func testMovieAndOrdinarySeriesResolveTogetherBeforeTheLibraryListOrArtwork() async throws {
        let fixture = CorpusDataFixture()
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        fixture.library.held = ["api/v1/libraries"]
        defer {
            fixture.library.held.removeAll()
            fixture.library.release()
        }
        let andor = HomeMediaKind.series.contentId(LibraryFixtures.id(0x202))
        let seriesCard = "series:" + andor.mediaId
        fixture.library.series[CorpusSession.shows]?[andor.mediaId] = (
            1, LibraryFixtures.Series(id: andor.mediaId, library: CorpusSession.shows, title: "Andor"))
        let references = HomeReferences()
        references.answers = [
            movie: ContentRoute(item: movie, libraryId: CorpusSession.movies, seriesId: nil, seasonId: nil),
            andor: ContentRoute(item: andor, libraryId: CorpusSession.shows, seriesId: nil, seasonId: nil),
        ]
        let images = BrowseFixtureImages()
        let feed = LiveHomeFeed(data: fixture.data, lookup: references.read)
        let identity = CorpusSession.identity()
        fixture.data.follow(.ready(identity))
        // The store attaches after ready. Use its production coalescing window.
        let store = BrowseStore(catalog: LiveLibraryCatalog(data: fixture.data), home: feed, images: images)
        store.bind(identity.authority)
        let home = try XCTUnwrap(store.home)
        let reading = Task { await home.loadIfNeeded() }
        let start = ContinuousClock.now + .seconds(3)
        while (home.presentation.status != .ready || fixture.library.waitingCount != 1), ContinuousClock.now < start {
            try await Task.sleep(for: .milliseconds(5))
        }
        guard home.presentation.status == .ready else { return XCTFail("Home waited for the list") }
        XCTAssertEqual(fixture.library.waitingCount, 1)
        await reading.value
        XCTAssertTrue(references.requests.isEmpty)
        home.setVisible(true, row: continuing, card: movieCard)
        home.setVisible(true, row: "recently_added", card: seriesCard)
        let deadline = ContinuousClock.now + .seconds(3)
        while home.route(row: "recently_added", card: seriesCard) == nil, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertEqual(references.requests, [[movie, andor]])
        XCTAssertEqual(fixture.library.paths(), ["api/v1/libraries"])
        let selected = try XCTUnwrap(home.route(row: "recently_added", card: seriesCard))
        XCTAssertEqual(selected.kind, .series)
        XCTAssertEqual(selected.media.value, andor.mediaId)
        XCTAssertEqual(selected.library.value, CorpusSession.shows)
        let key = try XCTUnwrap(home.presentation.rows.first?.cards.first?.poster)
        let missing = await images.image(for: key)
        XCTAssertNil(missing)
        let film = try XCTUnwrap(home.route(row: continuing, card: movieCard))
        XCTAssertEqual(film.library.value, CorpusSession.movies)
        XCTAssertEqual(home.playRequest(row: continuing, card: movieCard)?.route, film)

        fixture.library.held.removeAll()
        fixture.library.release()
        await fixture.data.librariesReady()
        let detail = LiveDetailRecords(data: fixture.data)
        guard case .loaded(.series(let show, _, _), _) = await detail.record(for: selected.item),
              case .loaded(.movie(let record), _) = await detail.record(for: film.item) else {
            return XCTFail("The placed routes did not load their detail pages")
        }
        XCTAssertEqual(show.id, andor.mediaId)
        XCTAssertEqual(record.id, movie.mediaId)
        XCTAssertEqual(fixture.library.paths().filter { $0.contains("series-bundles") },
                       ["api/v1/libraries/" + CorpusSession.shows + "/series-bundles:fetch"])
        XCTAssertEqual(fixture.library.paths().filter { $0.hasSuffix("movie-batches:fetch") }.count, 1)
        await home.loadIfNeeded()
        XCTAssertEqual(references.requests.count, 1)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        XCTAssertEqual(home.route(row: "recently_added", card: seriesCard), selected)
    }

    @MainActor
    func testColdMovieAndActualNextEpisodeWhileMovieSyncIsBlocked() async throws {
        let fixture = CorpusDataFixture()
        fixture.library.held = ["api/v1/libraries/" + CorpusSession.movies + "/movie-batches:fetch"]
        defer {
            fixture.library.held.removeAll()
            fixture.library.release()
        }
        let references = HomeReferences()
        references.answers = [
            movie: ContentRoute(item: movie, libraryId: CorpusSession.movies, seriesId: nil, seasonId: nil),
            episode: ContentRoute(item: episode, libraryId: CorpusSession.shows, seriesId: series, seasonId: season.mediaId),
            season: ContentRoute(item: season, libraryId: CorpusSession.shows, seriesId: series, seasonId: nil),
        ]
        let model = await load(fixture, references)
        await LibraryFixtures.settle { fixture.library.waitingCount == 1 }
        XCTAssertEqual(fixture.library.waitingCount, 1)
        XCTAssertNil(model.route(row: continuing, card: movieCard))
        model.setVisible(true, row: continuing, card: movieCard)
        model.setVisible(true, row: continuing, card: showCard)
        model.setVisible(true, row: collection, card: "season:" + season.mediaId)
        model.setVisible(true, row: collection, card: "episode:" + episode.mediaId)
        await LibraryFixtures.settle { model.route(row: continuing, card: self.showCard) != nil }
        XCTAssertEqual(references.requests, [[movie, episode, season]])
        XCTAssertEqual(model.route(row: continuing, card: movieCard)?.library.value, CorpusSession.movies)
        XCTAssertEqual(model.playRequest(row: continuing, card: movieCard)?.hint, .resume)
        let route = try XCTUnwrap(model.route(row: continuing, card: showCard))
        XCTAssertEqual(route.kind, .episode)
        XCTAssertEqual(route.media.value, episode.mediaId)
        XCTAssertEqual(route.series?.value, series)
        XCTAssertEqual(model.playRequest(row: continuing, card: showCard),
                       BrowsePlayRequest(route: route, hint: .nextEpisode, source: .homeContinueWatching))
        XCTAssertEqual(model.route(row: collection, card: "episode:" + episode.mediaId), route)
        XCTAssertEqual(model.route(row: collection, card: "season:" + season.mediaId)?.kind, .season)
        XCTAssertFalse(fixture.library.paths().contains { $0.contains("series-bundles") })

        let detail = LiveDetailRecords(data: fixture.data)
        let answer = await detail.record(for: route.item)
        guard case .loaded(.episode(let selected, _, _), _) = answer else { return XCTFail("Episode failed to open") }
        XCTAssertEqual(selected.id, episode.mediaId)
        _ = await detail.record(for: route.item)
        XCTAssertEqual(fixture.library.paths().filter { $0.contains("series-bundles") },
                       ["api/v1/libraries/" + CorpusSession.shows + "/series-bundles:fetch"])
        fixture.library.held.removeAll()
        fixture.library.release()
        await fixture.data.librariesReady()
        await model.loadIfNeeded()
        XCTAssertEqual(references.requests.count, 1)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
    }

    @MainActor
    func testUnavailableForeignAndMismatchedAnswersCannotOpenOrBecomeARefreshLoop() async throws {
        let fixture = CorpusDataFixture()
        let references = HomeReferences()
        let other = HomeMediaKind.series.contentId(LibraryFixtures.id(0x202))
        references.answers = [
            episode: ContentRoute(item: episode, libraryId: LibraryFixtures.id(0xbad), seriesId: series, seasonId: nil),
            season: ContentRoute(item: other, libraryId: CorpusSession.shows, seriesId: nil, seasonId: nil),
        ]
        let model = await load(fixture, references)
        model.setVisible(true, row: continuing, card: showCard)
        model.setVisible(true, row: "recently_added", card: "series:" + other.mediaId)
        model.setVisible(true, row: collection, card: "season:" + season.mediaId)
        await LibraryFixtures.settle { model.presentation.rows.first?.cards.last?.availability == .unavailable }
        for _ in 0..<4 {
            await model.loadIfNeeded()
            await Task.yield()
        }
        XCTAssertEqual(references.requests, [[episode, other, season]])
        XCTAssertNil(model.route(row: continuing, card: showCard))
        XCTAssertNil(model.playRequest(row: continuing, card: showCard))
        XCTAssertNil(model.route(row: "recently_added", card: "series:" + other.mediaId))
        XCTAssertNil(model.route(row: collection, card: "season:" + season.mediaId))
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        await fixture.syncShows()
        XCTAssertNil(model.route(row: continuing, card: showCard), "A cache hit cannot overturn a denial")
    }

    @MainActor
    func testReferenceMustMatchAnAlreadyPublishedLibraryDirectory() async throws {
        enum Listing: CaseIterable { case removed, empty, wrongKind, duplicate }
        for listing in Listing.allCases {
            let fixture = CorpusDataFixture()
            switch listing {
            case .removed:
                fixture.library.libraries.removeAll { $0.id == CorpusSession.shows }
            case .empty:
                fixture.library.libraries = []
            case .wrongKind:
                let index = try XCTUnwrap(fixture.library.libraries.firstIndex { $0.id == CorpusSession.shows })
                fixture.library.libraries[index].type = 0
            case .duplicate:
                fixture.library.libraries.append(.init(id: CorpusSession.shows, name: "Other", type: 1))
            }
            let references = HomeReferences()
            references.answers[episode] = ContentRoute(item: episode, libraryId: CorpusSession.shows, seriesId: series,
                                                       seasonId: season.mediaId)
            let home = await load(fixture, references)
            await fixture.data.librariesReady()
            home.setVisible(true, row: continuing, card: showCard)
            await LibraryFixtures.settle { home.presentation.rows.first?.cards.last?.availability != .checking }
            XCTAssertEqual(home.presentation.rows.first?.cards.last?.availability, .unavailable, "\(listing)")
            XCTAssertNil(home.route(row: continuing, card: showCard))
            XCTAssertNil(home.playRequest(row: continuing, card: showCard))
            XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
            XCTAssertFalse(fixture.library.paths().contains { $0.contains("series-bundles") })
        }
    }

    @MainActor
    func testLateSyncCanRepairAnOfflineLookupWithoutWaitingForItsAnswer() async throws {
        let fixture = CorpusDataFixture()
        let references = HomeReferences()
        references.held = true
        references.offline = true
        let model = await load(fixture, references)
        model.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { !references.waiting.isEmpty }
        XCTAssertEqual(references.waiting.count, 1)
        await fixture.syncShows()
        XCTAssertEqual(model.route(row: continuing, card: showCard)?.media.value, episode.mediaId)
        references.release()
        for _ in 0..<5 { await Task.yield() }
        XCTAssertEqual(model.route(row: continuing, card: showCard)?.media.value, episode.mediaId)
        XCTAssertEqual(references.requests.count, 1)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
    }

    @MainActor
    func testLateReferenceCannotUndoADeletionRemovalOrDisagreementWithTheCache() async throws {
        enum Change: CaseIterable { case deleted, unlisted, conflictingParent }
        for change in Change.allCases {
            let fixture = CorpusDataFixture()
            let references = HomeReferences()
            references.held = true
            let parent = change == .conflictingParent ? LibraryFixtures.id(0x202) : series
            references.answers[episode] = ContentRoute(item: episode, libraryId: CorpusSession.shows, seriesId: parent,
                                                      seasonId: season.mediaId)
            let model = await load(fixture, references)
            await fixture.data.librariesReady()
            model.setVisible(true, row: continuing, card: showCard)
            await LibraryFixtures.settle { references.waiting.count == 1 }
            XCTAssertEqual(references.waiting.count, 1)
            switch change {
            case .deleted:
                fixture.library.series[CorpusSession.shows] = [:]
                await fixture.syncShows()
            case .unlisted:
                let original = fixture.library.libraries
                fixture.library.libraries.removeAll { $0.id == CorpusSession.shows }
                let scope = try XCTUnwrap(fixture.data.scope)
                await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
                fixture.library.libraries = original
                await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
            case .conflictingParent:
                await fixture.syncShows()
                XCTAssertEqual(model.route(row: continuing, card: showCard)?.series?.value, series)
            }
            references.release()
            await LibraryFixtures.settle { model.presentation.rows.first?.cards.last?.availability == .unavailable }
            XCTAssertEqual(model.presentation.rows.first?.cards.last?.availability, .unavailable, "\(change)")
            XCTAssertNil(model.route(row: continuing, card: showCard))
            XCTAssertNil(model.playRequest(row: continuing, card: showCard))
            await model.loadIfNeeded()
            XCTAssertEqual(references.requests, [[episode]])
            XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        }
    }

    @MainActor
    private func homeWithEpisode(_ fixture: CorpusDataFixture) async throws -> HomeFeedModel {
        let identity = CorpusSession.identity()
        await fixture.ready(identity)
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        let path = "api/v1/media/references:resolve"
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        // Return only the requested episode from the shared server fixture.
        var root = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body) as? [String: Any])
        var data = try XCTUnwrap(root["data"] as? [String: Any])
        let items = try XCTUnwrap(data["items"] as? [[String: Any]])
        data["items"] = items.filter { ($0["media_id"] as? [String: String])?["Episode"] == episode.mediaId }
        root["data"] = data
        fixture.json.answer(path, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root)))
        let home = HomeFeedModel(feed: LiveHomeFeed(data: fixture.data), coalesce: { await Task.yield() })
        home.bind(identity.authority)
        await home.loadIfNeeded()
        return home
    }

    @MainActor
    func testOnlyTheVisibleContinueWatchingActionIsRequestedThroughSharedData() async throws {
        let fixture = CorpusDataFixture()
        let home = try await homeWithEpisode(fixture)
        let path = "api/v1/media/references:resolve"
        home.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { home.route(row: self.continuing, card: self.showCard) != nil }
        let route = try XCTUnwrap(home.route(row: continuing, card: showCard))
        XCTAssertEqual(route.item, ItemKey(kind: .episode, media: episode.mediaId, series: series, library: CorpusSession.shows))
        XCTAssertEqual(home.playRequest(row: continuing, card: showCard)?.hint, .nextEpisode)
        XCTAssertEqual(home.route(row: collection, card: "episode:" + episode.mediaId), route)
        let request = try XCTUnwrap(fixture.json.requests.last)
        guard case .json(let body) = request.body else { return XCTFail("Expected reference JSON") }
        let post = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(post["media_ids"] as? [[String: String]], [["Episode": episode.mediaId]])
        home.setVisible(true, row: collection, card: "episode:" + episode.mediaId)
        await home.loadIfNeeded()
        for _ in 0..<5 { await Task.yield() }
        XCTAssertEqual(fixture.json.paths(), [LiveHomeFeed.capabilitiesPath, "api/v1/home", path])
        XCTAssertFalse(fixture.library.paths().contains { $0.contains("series-bundles") })
    }

    @MainActor
    func testSharedAnswerCannotRestoreAnEpisodeAfterLibraryRemovalAndRelisting() async throws {
        let fixture = CorpusDataFixture()
        let home = try await homeWithEpisode(fixture)
        let scope = try XCTUnwrap(fixture.data.scope)
        let path = "api/v1/media/references:resolve"
        let directory = fixture.library.libraries
        fixture.json.held = [path]
        home.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { fixture.json.waitingCount == 1 }
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.library.libraries.removeAll { $0.id == CorpusSession.shows }
        await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
        fixture.library.libraries = directory
        await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
        fixture.json.held.removeAll()
        fixture.json.release()
        await LibraryFixtures.settle { home.presentation.rows.first?.cards.last?.availability != .checking }
        XCTAssertNotEqual(home.presentation.rows.first?.cards.last?.availability, .checking)
        XCTAssertNil(home.route(row: continuing, card: showCard))
        XCTAssertNil(home.playRequest(row: continuing, card: showCard))
        await home.loadIfNeeded()
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        XCTAssertEqual(fixture.json.count(path), 1)
        await home.refresh()
        home.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { home.route(row: self.continuing, card: self.showCard) != nil }
        XCTAssertEqual(home.route(row: continuing, card: showCard)?.media.value, episode.mediaId)
        XCTAssertEqual(fixture.json.count(path), 2)
    }

    @MainActor
    func testRefusedDirectoryBlocksHomeUntilANewerListSucceeds() async throws {
        let fixture = CorpusDataFixture()
        let home = try await homeWithEpisode(fixture)
        let scope = try XCTUnwrap(fixture.data.scope)
        let path = "api/v1/media/references:resolve"
        let list = "api/v1/libraries"
        XCTAssertNotNil(home.route(row: continuing, card: movieCard))
        fixture.library.held = [list]
        let older = Task { await fixture.data.repository.refreshLibraries(scope, syncSelected: false) }
        await LibraryFixtures.settle { fixture.library.waitingCount == 1 }
        XCTAssertEqual(fixture.library.waitingCount, 1)
        fixture.library.held.removeAll()
        fixture.library.statuses[list] = 403
        await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
        XCTAssertTrue(home.presentation.rows.isEmpty)
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.status, .error)
        home.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { home.presentation.rows.first?.cards.last?.availability != .checking }
        XCTAssertNil(home.route(row: continuing, card: showCard))
        XCTAssertNil(home.playRequest(row: continuing, card: showCard))
        XCTAssertNil(home.route(row: continuing, card: movieCard))
        XCTAssertEqual(fixture.json.count(path), 0)

        // A success from the request that preceded the refusal is too old.
        fixture.library.statuses[list] = nil
        fixture.library.release()
        _ = await older.value
        await home.loadIfNeeded()
        XCTAssertNil(home.playRequest(row: continuing, card: movieCard))
        XCTAssertTrue(home.presentation.rows.isEmpty)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)

        // An unavailable server may normally fall back to a saved list.
        // That list predates the refusal and cannot restore access.
        fixture.library.statuses[list] = 503
        await fixture.data.repository.refreshLibraries(scope)
        await home.refresh()
        XCTAssertTrue(home.presentation.rows.isEmpty)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        XCTAssertEqual(fixture.json.count(path), 0)

        fixture.library.statuses.removeAll()
        await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
        await home.loadIfNeeded()
        home.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { home.route(row: self.continuing, card: self.showCard) != nil }
        XCTAssertEqual(home.route(row: continuing, card: showCard)?.media.value, episode.mediaId)
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 2)
    }

    @MainActor
    func testRefusedReferenceBatchWithdrawsWarmActionsBeforeAnotherSessionEvent() async throws {
        let fixture = CorpusDataFixture()
        let identity = CorpusSession.identity()
        await fixture.ready(identity)
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        let path = "api/v1/media/references:resolve"
        fixture.json.answer(path, NativeResponse(status: 403))
        let home = HomeFeedModel(feed: LiveHomeFeed(data: fixture.data), coalesce: { await Task.yield() })
        home.bind(identity.authority)
        await home.loadIfNeeded()
        XCTAssertNotNil(home.route(row: continuing, card: movieCard))
        home.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { home.presentation.status == .error ||
            home.presentation.rows.first?.cards.last?.availability == .retryable }
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertEqual(home.presentation.status, .error)
        XCTAssertTrue(home.presentation.rows.isEmpty)
        XCTAssertNil(home.route(row: continuing, card: movieCard))
        XCTAssertNil(home.playRequest(row: continuing, card: movieCard))
        await fixture.syncShows()
        await home.loadIfNeeded()
        XCTAssertTrue(home.presentation.rows.isEmpty)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        XCTAssertEqual(fixture.json.count(path), 1)
    }

    @MainActor
    func testMissingReferenceServiceLeavesCachedMoviesUsableAndDoesNotRetryOnItsOwn() async throws {
        let fixture = CorpusDataFixture()
        let identity = CorpusSession.identity()
        await fixture.ready(identity)
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        let path = "api/v1/media/references:resolve"
        // The fake server, like an older router, answers unregistered paths with 404.
        let home = HomeFeedModel(feed: LiveHomeFeed(data: fixture.data), coalesce: { await Task.yield() })
        home.bind(identity.authority)
        await home.loadIfNeeded()
        let warm = try XCTUnwrap(home.route(row: continuing, card: movieCard))
        home.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { home.presentation.rows.first?.cards.last?.availability == .retryable }
        XCTAssertEqual(home.presentation.rows.first?.cards.last?.availability, .retryable)
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.status, .ready)
        XCTAssertEqual(home.playRequest(row: continuing, card: movieCard)?.route, warm)
        XCTAssertNil(home.route(row: continuing, card: showCard))
        XCTAssertEqual(fixture.json.count(path), 1)
        await fixture.syncShows()
        XCTAssertEqual(home.route(row: continuing, card: showCard)?.media.value, episode.mediaId)
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
    }

    @MainActor
    func testClearingTheCacheRejectsALateReferenceDuringTheSameLogin() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        let references = HomeReferences()
        references.held = true
        references.answers[episode] = ContentRoute(item: episode, libraryId: CorpusSession.shows,
                                                   seriesId: series, seasonId: season.mediaId)
        let feed = LiveHomeFeed(data: fixture.data, lookup: references.read)
        guard case .ready(let snapshot) = await feed.home() else { return XCTFail("Home failed to load") }
        let target = HomeTarget(try XCTUnwrap(snapshot.rows.first?.items.last?.playback?.target))
        let session = try XCTUnwrap(fixture.data.featureSession)
        let old = Task { try await feed.resolveTargets([target]) }
        await LibraryFixtures.settle { references.waiting.count == 1 }
        XCTAssertEqual(references.waiting.count, 1)
        fixture.data.clearCaches(server: LibraryFixtures.server, account: nil)
        await fixture.data.librariesReady()
        XCTAssertEqual(fixture.data.featureSession, session)
        references.release()
        do {
            _ = try await old.value
            XCTFail("The lookup predates the new repository binding")
        } catch is CancellationError {}
        guard case .ready = await feed.home() else { return XCTFail("Home failed to reload") }
        let current = try await feed.resolveTargets([target])
        XCTAssertEqual(current.compactMap { $0?.media.value }, [episode.mediaId])
    }

    @MainActor
    func testAnOldReadyIntervalCannotAnswerAfterReentryOrGrantReduction() async throws {
        let fixture = CorpusDataFixture()
        let references = HomeReferences()
        references.held = true
        references.answers[episode] = ContentRoute(item: episode, libraryId: CorpusSession.shows, seriesId: series,
                                                  seasonId: season.mediaId)
        let model = await load(fixture, references)
        model.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { !references.waiting.isEmpty }
        XCTAssertEqual(references.waiting.count, 1)
        fixture.data.follow(.connecting(server: LibraryFixtures.server))
        fixture.data.follow(.ready(CorpusSession.identity()))
        await model.loadIfNeeded()
        references.release()
        for _ in 0..<5 { await Task.yield() }
        XCTAssertNil(model.route(row: continuing, card: showCard))
        model.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { model.route(row: self.continuing, card: self.showCard) != nil }
        XCTAssertEqual(model.route(row: continuing, card: showCard)?.media.value, episode.mediaId)
        fixture.data.follow(.ready(CorpusSession.identity(permitted: [CorpusSession.movies])))
        XCTAssertNil(model.route(row: continuing, card: showCard))
        XCTAssertTrue(model.presentation.rows.isEmpty)
        await model.loadIfNeeded()
        model.setVisible(true, row: continuing, card: showCard)
        await LibraryFixtures.settle { model.presentation.rows.first?.cards.last?.availability == .unavailable }
        XCTAssertNil(model.route(row: continuing, card: showCard))
        XCTAssertEqual(references.requests.count, 3)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 3)
    }
}
