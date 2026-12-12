import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Pause exactly between the live feed building its snapshot and the
/// consumer receiving it. Repository publications keep their normal timing.
@MainActor
private final class HeldHomeAnswer: HomeUpdateSource {
    private let feed: LiveHomeFeed
    private var delivery: CheckedContinuation<Void, Never>?
    var holding = true
    var waiting: Bool { delivery != nil }
    var homeAuthority: Authority? { feed.homeAuthority }

    init(_ data: LiveClientData) { feed = LiveHomeFeed(data: data) }

    func observeHome(_ receive: @escaping @MainActor (HomeChange) -> Void) {
        feed.observeHome(receive)
    }

    func home() async -> HomeFeedOutcome {
        let snapshot = await feed.home()
        if holding { await withCheckedContinuation { delivery = $0 } }
        return snapshot
    }

    func release() {
        let pending = delivery
        delivery = nil
        pending?.resume()
    }
}

/// Exercise the live decoder, the repository's actual FlatBuffers publications
/// and the retained Home model together.
final class LiveHomeUpdatesTests: XCTestCase {
    private let arrival = "movie:" + LibraryFixtures.id(0x101)
    private let show = "series:" + LibraryFixtures.id(0x201)
    private let collection = "collection_000000000000400080000000000000c0"
    private let continuing = "continue_watching"

    @MainActor
    private func store(_ fixture: CorpusDataFixture, _ identity: NativeSessionIdentity = CorpusSession.identity())
        -> BrowseStore {
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        let sources = fixture.data.makeClientData()
        let store = BrowseStore(catalog: LiveLibraryCatalog(data: fixture.data), home: sources.home,
                                images: BrowseFixtureImages())
        store.bind(identity.authority)
        fixture.data.follow(.ready(identity))
        return store
    }

    @MainActor
    func testHomeBeforeTheListRendersAndUpdatesWhenMovieSyncFinishes() async throws {
        let fixture = CorpusDataFixture()
        fixture.library.held = ["api/v1/libraries"]
        let store = store(fixture)
        let home = try XCTUnwrap(store.home)
        let read = Task { await home.loadIfNeeded() }
        await LibraryFixtures.settle { home.presentation.status == .ready && fixture.library.waitingCount == 1 }
        XCTAssertEqual(fixture.library.waitingCount, 1)
        XCTAssertEqual(home.presentation.status, .ready, "Home cannot depend on the library list")
        XCTAssertNil(home.route(row: continuing, card: arrival))
        let initial = home.presentation
        let scroll = BrowseViewport(item: "recently_added", index: 1)
        let rail = BrowseViewport(item: show, index: 1)
        store.viewports.record(scroll, for: "home")
        store.viewports.record(rail, for: "home:continue-watching")
        fixture.library.held.removeAll()
        fixture.library.release()
        await read.value
        await fixture.data.librariesReady()
        let movie = BrowseDetailRoute(kind: .movie, media: BrowseID(LibraryFixtures.id(0x101))!,
                                      library: BrowseID(CorpusSession.movies)!)
        XCTAssertEqual(home.route(row: continuing, card: arrival), movie)
        XCTAssertEqual(home.playRequest(row: continuing, card: arrival),
                       BrowsePlayRequest(route: movie, hint: .resume, source: .homeContinueWatching))
        XCTAssertEqual(home.presentation.rows.map(\.id), initial.rows.map(\.id))
        XCTAssertEqual(home.presentation.rows.first?.cards.last, initial.rows.first?.cards.last)
        XCTAssertEqual(store.viewports.viewport(for: "home"), scroll)
        XCTAssertEqual(store.viewports.viewport(for: "home:continue-watching"), rail)
        await home.loadIfNeeded()
        XCTAssertEqual(fixture.json.paths(), [LiveHomeFeed.capabilitiesPath, "api/v1/home"])
        XCTAssertFalse(fixture.library.paths().contains { $0.contains("series-bundles") })
    }

    @MainActor
    func testPublicationBetweenSnapshotAndDeliveryIsNotLostOnInitialLoadOrRefresh() async throws {
        let fixture = CorpusDataFixture()
        let movies = fixture.library.movies[CorpusSession.movies]
        fixture.library.movies[CorpusSession.movies] = [:]
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        let identity = CorpusSession.identity()
        await fixture.ready(identity)
        let repository = fixture.data.repository
        let scope = try XCTUnwrap(fixture.data.scope)
        let info = try XCTUnwrap(repository.state.libraries.first { $0.id == CorpusSession.movies })
        let source = HeldHomeAnswer(fixture.data)
        defer {
            source.holding = false
            source.release()
        }
        let home = HomeFeedModel(feed: source)
        home.bind(identity.authority)

        let first = Task { await home.loadIfNeeded() }
        await LibraryFixtures.settle { source.waiting }
        guard source.waiting else { return XCTFail("The initial read did not reach delivery") }
        fixture.library.movies[CorpusSession.movies] = movies
        await repository.syncMovieLibrary(scope, info)
        await fixture.syncShows()
        source.release()
        await first.value
        XCTAssertEqual(home.route(row: continuing, card: show)?.media.value, LibraryFixtures.id(0x401))
        let movie = try XCTUnwrap(home.route(row: continuing, card: arrival))

        let second = Task { await home.refresh() }
        await LibraryFixtures.settle { source.waiting }
        guard source.waiting else { return XCTFail("Refresh did not reach delivery") }
        fixture.library.series[CorpusSession.shows] = [:]
        await fixture.syncShows()
        // A later update to another library must not hide the deletion.
        await repository.syncMovieLibrary(scope, info)
        XCTAssertNil(home.route(row: continuing, card: show))
        source.release()
        await second.value
        XCTAssertNil(home.route(row: continuing, card: show), "The older snapshot must not restore the deleted episode")
        XCTAssertNil(home.playRequest(row: continuing, card: show))
        XCTAssertEqual(home.route(row: continuing, card: arrival), movie)
        await home.loadIfNeeded()
        XCTAssertEqual(fixture.json.count("api/v1/home"), 2)
    }

    @MainActor
    func testRelistingALibraryCannotReviveAnOlderSnapshotWhileItIsBeingDelivered() async throws {
        let fixture = CorpusDataFixture()
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
        await fixture.ready()
        await fixture.syncShows()
        let repository = fixture.data.repository
        let scope = try XCTUnwrap(fixture.data.scope)
        let source = HeldHomeAnswer(fixture.data)
        defer {
            source.holding = false
            source.release()
        }
        let home = HomeFeedModel(feed: source)
        home.bind(scope.authority)
        let read = Task { await home.loadIfNeeded() }
        await LibraryFixtures.settle { source.waiting }
        guard source.waiting else { return XCTFail("The read did not reach delivery") }

        let original = fixture.library.libraries
        fixture.library.libraries.removeAll { $0.id == CorpusSession.shows }
        await repository.refreshLibraries(scope, syncSelected: false)
        fixture.library.libraries = original
        await repository.refreshLibraries(scope, syncSelected: false)
        source.release()
        await read.value

        XCTAssertNil(home.route(row: continuing, card: show))
        XCTAssertNil(home.playRequest(row: continuing, card: show))
        XCTAssertNotNil(home.route(row: continuing, card: arrival))
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
    }

    @MainActor
    func testLateSeriesArchiveUpdatesTheActionAndAllOccurrencesWithoutRefetchingHome() async throws {
        let fixture = CorpusDataFixture()
        let home = try XCTUnwrap(store(fixture).home)
        await fixture.data.librariesReady()
        await home.loadIfNeeded()
        XCTAssertNil(home.route(row: continuing, card: show))
        let firstMovie = home.presentation.rows.first?.cards.first
        await fixture.syncShows()
        let episode = LibraryFixtures.id(0x401)
        let parent = BrowseID(LibraryFixtures.id(0x201))
        let route = BrowseDetailRoute(kind: .episode, media: BrowseID(episode)!, series: parent,
                                      library: BrowseID(CorpusSession.shows)!)
        XCTAssertEqual(home.route(row: continuing, card: show), route)
        XCTAssertEqual(home.route(row: collection, card: "episode:" + episode), route)
        XCTAssertEqual(home.route(row: collection, card: "season:" + LibraryFixtures.id(0x301))?.series, parent)
        XCTAssertEqual(home.playRequest(row: continuing, card: show)?.hint, .nextEpisode)
        XCTAssertEqual(home.playRequest(row: collection, card: "episode:" + episode)?.hint, .play)
        XCTAssertEqual(home.presentation.rows.first?.cards.first, firstMovie)
        for _ in 0..<3 { await home.loadIfNeeded() }
        XCTAssertEqual(fixture.json.paths(), [LiveHomeFeed.capabilitiesPath, "api/v1/home"])
        XCTAssertEqual(fixture.library.paths().filter { $0.hasSuffix("series-bundles:sync") }.count, 1)
    }

    @MainActor
    func testDeletionAndAccessWithdrawalRemoveRetainedRoutesEvenWithUnchangedAuthority() async throws {
        let fixture = CorpusDataFixture()
        let store = store(fixture)
        let home = try XCTUnwrap(store.home)
        await fixture.data.librariesReady()
        await home.loadIfNeeded()
        XCTAssertNotNil(home.route(row: continuing, card: arrival))
        let repository = fixture.data.repository
        let scope = try XCTUnwrap(fixture.data.scope)
        let info = try XCTUnwrap(repository.state.libraries.first { $0.id == CorpusSession.movies })
        fixture.library.movies[info.id] = [:]
        await repository.syncMovieLibrary(scope, info)
        XCTAssertNil(home.route(row: continuing, card: arrival))
        XCTAssertNil(home.playRequest(row: continuing, card: arrival))
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)

        await fixture.syncShows()
        XCTAssertNotNil(home.route(row: continuing, card: show))
        fixture.data.follow(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
        XCTAssertTrue(home.presentation.rows.isEmpty)
        XCTAssertNil(home.route(row: continuing, card: show))
        await home.loadIfNeeded()
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        let reduced = CorpusSession.identity(permitted: [CorpusSession.movies])
        XCTAssertEqual(store.authority, reduced.authority)
        fixture.data.follow(.ready(reduced))
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.status, .ready)
        XCTAssertNil(home.route(row: continuing, card: show))
        fixture.data.follow(.ready(reduced))
        await home.loadIfNeeded()
        XCTAssertEqual(fixture.json.count("api/v1/home"), 2)
    }

    @MainActor
    func testEarlierSeriesSyncCannotRestoreALibraryRemovedWhileItsFetchIsInFlight() async throws {
        let fixture = CorpusDataFixture()
        let home = try XCTUnwrap(store(fixture).home)
        await fixture.data.librariesReady()
        await home.loadIfNeeded()
        let scope = try XCTUnwrap(fixture.data.scope)
        let repository = fixture.data.repository
        let fetch = "api/v1/libraries/" + CorpusSession.shows + "/series-bundles:fetch"
        fixture.library.held = [fetch]
        let sync = Task { await fixture.syncShows() }
        await LibraryFixtures.settle { fixture.library.waitingCount == 1 }
        XCTAssertEqual(fixture.library.waitingCount, 1)
        fixture.library.libraries.removeAll { $0.id == CorpusSession.shows }
        await repository.refreshLibraries(scope, syncSelected: false)
        XCTAssertEqual(repository.state.libraries.map(\.id), [CorpusSession.movies])
        fixture.library.held.removeAll()
        fixture.library.release()
        await sync.value
        XCTAssertEqual(repository.state.libraries.map(\.id), [CorpusSession.movies])
        XCTAssertNil(home.route(row: continuing, card: show))
        XCTAssertNil(home.playRequest(row: continuing, card: show))
        XCTAssertNotNil(home.route(row: continuing, card: arrival))
        await home.loadIfNeeded()
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        await home.refresh()
        XCTAssertNil(home.route(row: continuing, card: show))
        XCTAssertNotNil(home.route(row: continuing, card: arrival))
    }

    @MainActor
    func testChangingALibraryKindWithdrawsTheActionWithoutDisturbingOtherRows() async throws {
        let fixture = CorpusDataFixture()
        let home = try XCTUnwrap(store(fixture).home)
        await fixture.data.librariesReady()
        await home.loadIfNeeded()
        await fixture.syncShows()
        XCTAssertNotNil(home.route(row: continuing, card: show))
        let original = try XCTUnwrap(home.playRequest(row: continuing, card: arrival))
        let scope = try XCTUnwrap(fixture.data.scope)
        let index = try XCTUnwrap(fixture.library.libraries.firstIndex { $0.id == CorpusSession.shows })
        fixture.library.libraries[index].type = 0
        await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
        XCTAssertNil(home.route(row: continuing, card: show))
        XCTAssertNil(home.playRequest(row: continuing, card: show))
        XCTAssertEqual(home.playRequest(row: continuing, card: arrival), original)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
    }

    @MainActor
    func testRefreshKeepsRowsThroughAnOutageButDropsThemOnAnAccessRefusal() async throws {
        let fixture = CorpusDataFixture()
        let home = try XCTUnwrap(store(fixture).home)
        await fixture.data.librariesReady()
        await home.loadIfNeeded()
        let first = try XCTUnwrap(home.route(row: continuing, card: arrival))
        let path = "api/v1/home"
        fixture.json.errors[path] = .unreachable
        await home.refresh()
        XCTAssertEqual(home.presentation.status, .error)
        XCTAssertEqual(home.route(row: continuing, card: arrival), first)
        fixture.json.errors[path] = nil
        fixture.json.answer(path, NativeResponse(status: 403))
        await home.refresh()
        XCTAssertEqual(home.presentation.status, .error)
        XCTAssertTrue(home.presentation.rows.isEmpty)
        XCTAssertNil(home.route(row: continuing, card: arrival))
        XCTAssertNil(home.playRequest(row: continuing, card: arrival))
        await fixture.syncShows()
        for _ in 0..<4 { await home.loadIfNeeded() }
        XCTAssertTrue(home.presentation.rows.isEmpty)
        XCTAssertEqual(fixture.json.count(path), 3)
    }

    @MainActor
    func testDataMovingToAnotherAccountCannotReadAheadOfTheBrowseBinding() async throws {
        let fixture = CorpusDataFixture()
        let home = try XCTUnwrap(store(fixture).home)
        await fixture.data.librariesReady()
        await home.loadIfNeeded()
        XCTAssertNotNil(home.route(row: continuing, card: arrival))
        fixture.data.follow(.ready(LibraryFixtures.identity(account: "other", server: "new-server",
                                                          permitted: [CorpusSession.movies])))
        XCTAssertTrue(home.presentation.rows.isEmpty)
        await home.loadIfNeeded()
        await fixture.data.librariesReady()
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
        XCTAssertNil(home.route(row: continuing, card: arrival))
        XCTAssertTrue(home.presentation.rows.isEmpty)
    }

    @MainActor
    func testCachedSeasonAndEpisodeMustAgreeWithTheirLibraryAndSeriesBundle() async throws {
        enum Mismatch: CaseIterable { case seasonLibrary, episodeBundle }
        for mismatch in Mismatch.allCases {
            let fixture = CorpusDataFixture()
            var first = CorpusDataFixture.severance
            var other = LibraryFixtures.Series(id: LibraryFixtures.id(0x202), library: CorpusSession.shows, title: "Other")
            let season = "season:" + first.seasons[0].id
            let episodeID = LibraryFixtures.id(0x401)
            switch mismatch {
            case .seasonLibrary:
                first.seasons[0].library = LibraryFixtures.id(0xbad)
            case .episodeBundle:
                // Both shows exist in this library, but the episode was
                // supplied in a different bundle from the one it names.
                let index = try XCTUnwrap(first.episodes.firstIndex { $0.id == episodeID })
                var misplaced = first.episodes.remove(at: index)
                misplaced.series = first.id
                other.episodes = [misplaced]
            }
            fixture.library.series[CorpusSession.shows] = [first.id: (1, first), other.id: (1, other)]
            let home = try XCTUnwrap(store(fixture).home)
            await fixture.data.librariesReady()
            await home.loadIfNeeded()
            await fixture.syncShows()
            for cached in [false, true] {
                if cached { await home.refresh() }
                XCTAssertNil(home.route(row: continuing, card: show), "\(mismatch)")
                XCTAssertNil(home.playRequest(row: continuing, card: show))
                XCTAssertNil(home.route(row: collection, card: "episode:" + episodeID))
                XCTAssertEqual(home.route(row: collection, card: season) != nil, mismatch == .episodeBundle)
                XCTAssertNotNil(home.route(row: "recently_added", card: "series:" + other.id))
                XCTAssertNotNil(home.route(row: continuing, card: arrival))
            }
        }
    }

    @MainActor
    func testRepeatingAndConflictingMovieIdentitiesNeverChooseTheFirstLibrary() async throws {
        let fixture = CorpusDataFixture()
        let other = LibraryFixtures.id(0xa3)
        let identity = CorpusSession.identity(permitted: [CorpusSession.movies, other])
        fixture.library.libraries.append(.init(id: other, name: "More", type: 0))
        var duplicate = CorpusDataFixture.arrival
        duplicate.library = other
        fixture.library.movies[other] = [1: (1, [duplicate])]
        let home = try XCTUnwrap(store(fixture, identity).home)
        await fixture.data.librariesReady()
        await home.loadIfNeeded()
        XCTAssertNotNil(home.route(row: continuing, card: arrival))
        let repository = fixture.data.repository
        let info = try XCTUnwrap(repository.state.libraries.first { $0.id == other })
        await repository.syncMovieLibrary(try XCTUnwrap(fixture.data.scope), info)
        XCTAssertNil(home.route(row: continuing, card: arrival))
        await home.refresh()
        XCTAssertNil(home.route(row: continuing, card: arrival))

        let repeated = CorpusDataFixture()
        repeated.library.movies[CorpusSession.movies]?[2] = (1, [CorpusDataFixture.arrival])
        let another = try XCTUnwrap(store(repeated).home)
        await repeated.data.librariesReady()
        await another.loadIfNeeded()
        XCTAssertNil(another.route(row: continuing, card: arrival))
        XCTAssertNotNil(another.route(row: "recently_added", card: "movie:" + LibraryFixtures.id(0x102)))
    }
}
