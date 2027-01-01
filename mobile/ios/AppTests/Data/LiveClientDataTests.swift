import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// The live composition's data on the fake server: bound by the session,
/// read by Browse's catalog and by detail pages, purged when the account
/// leaves. No network, Keychain or disk.
final class LiveClientDataTests: XCTestCase {
    /// Ready binds the data and reads the list with the first movie library
    /// synced; a renewal of the same grant changes nothing; a reconnect reads
    /// the list and the selected library again.
    @MainActor
    func testReadyBindsOnceAndARenewalStartsNothing() async throws {
        let fixture = LiveDataFixture()
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        XCTAssertEqual(fixture.server.paths(), ["api/v1/libraries", fixture.sync.movieSyncPath, fixture.sync.movieFetchPath])

        fixture.data.follow(.ready(fixture.identity(verifiedAt: "2026-12-05T00:00:30Z")))
        await fixture.data.librariesReady()
        XCTAssertEqual(fixture.server.requests.count, 3, "A renewed grant is the same scope")

        fixture.data.follow(.connecting(server: LibraryFixtures.server))
        fixture.data.follow(.ready(fixture.identity(verifiedAt: "2026-12-05T00:01:00Z")))
        await fixture.data.librariesReady()
        XCTAssertEqual(fixture.server.paths().suffix(2), ["api/v1/libraries", fixture.sync.movieSyncPath],
                       "Restored: the list and the selected library, with nothing to fetch")
    }

    /// Browse lists the permitted movie and series libraries with Android's
    /// cache copy as soon as the list is read, while the selected library
    /// still syncs; a kind the client does not know is not listed.
    @MainActor
    func testTheCatalogListsLibrariesWithTheirStatus() async throws {
        let fixture = LiveDataFixture()
        fixture.server.libraries.append(.init(id: fixture.music, name: "Music", type: 5))
        fixture.server.held = [fixture.sync.movieFetchPath]
        fixture.data.follow(.ready(fixture.identity(permitted: [fixture.sync.movies, fixture.sync.shows, fixture.music])))
        let catalog = fixture.catalog, box = SnapshotBox()
        let listing = Task { box.snapshot = await catalog.libraries() }
        await LibraryFixtures.settle { box.snapshot != nil && fixture.server.waitingCount == 1 }
        let early = box.snapshot
        fixture.server.release()
        await listing.value
        let listed = try XCTUnwrap(early, "Listed while the movie batch was still being fetched")
        XCTAssertEqual(listed.libraries.map(\.name), ["Movies", "Shows"])
        XCTAssertEqual(listed.libraries.map(\.kind), [.movies, .series])
        XCTAssertEqual(listed.status.freshness, .syncing)
        XCTAssertNil(listed.error)

        await fixture.data.librariesReady()
        let snapshot = await fixture.catalog.libraries()
        XCTAssertEqual(snapshot.status.freshness, .fresh)
        XCTAssertEqual(snapshot.status.health, "Cached 1/1 expected item(s); pending 0; failed 0.")
    }

    /// A movie library's query syncs it, then reads the server's prepared
    /// order (a server without the index service answers unsupported, with the
    /// library's status). Retry on a series library syncs its archive.
    @MainActor
    func testQuerySyncsThenReadsTheIndexAndRetrySyncsTheArchive() async throws {
        let fixture = LiveDataFixture()
        fixture.data.follow(.ready(fixture.identity()))
        let snapshot = await fixture.catalog.libraries()
        await fixture.data.librariesReady()
        let movies = try XCTUnwrap(snapshot.libraries.first { $0.kind == .movies })
        let response = await fixture.catalog.query(LibraryBrowseQuery(), in: movies)
        XCTAssertNil(response.capabilities)
        XCTAssertEqual(response.outcome, .unsupported(LiveLibraryIndex.unsupportedServer))
        XCTAssertEqual(response.status?.freshness, .fresh)
        XCTAssertEqual(fixture.server.count(fixture.sync.movieSyncPath), 2)
        XCTAssertEqual(fixture.json.paths(), [LiveLibraryIndex.capabilitiesPath])

        let shows = try XCTUnwrap(snapshot.libraries.first { $0.kind == .series })
        let unsynced = await fixture.catalog.query(LibraryBrowseQuery(), in: shows)
        XCTAssertEqual(unsynced.status?.freshness, .empty, "Series Browse reads no archive")
        XCTAssertEqual(fixture.server.count(fixture.sync.seriesSyncPath), 0)
        await fixture.catalog.retrySync(shows)
        XCTAssertEqual(fixture.server.count(fixture.sync.seriesSyncPath), 1)
        XCTAssertEqual(fixture.data.repository.state.freshness, .fresh(itemCount: 6), "Series, two seasons, three episodes")
    }

    /// Detail records map the synced references: identity, library, text,
    /// genres, credits, artwork keys and playability.
    @MainActor
    func testAMovieRecordComesFromItsLibrarysBatches() async throws {
        let fixture = LiveDataFixture()
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        let load = await fixture.records.record(for: ItemKey(kind: .movie, media: fixture.heat.id.uppercased(), series: nil,
                                                              library: fixture.sync.movies))
        guard case .loaded(.movie(let movie), let freshness) = load else { return XCTFail("Expected a movie, got \(load)") }
        XCTAssertEqual(freshness, .fresh)
        XCTAssertEqual(movie.id, fixture.heat.id)
        XCTAssertEqual(movie.library, fixture.sync.movies)
        XCTAssertEqual(movie.title, "Heat")
        XCTAssertEqual(movie.overview, "A heist.")
        XCTAssertEqual(movie.genres, ["Crime", "Drama"])
        XCTAssertEqual(movie.runtimeMinutes, 101)
        XCTAssertEqual(movie.voteAverage, 7.5)
        XCTAssertEqual(movie.tmdbID, 550)
        XCTAssertTrue(movie.playable)
        XCTAssertEqual(movie.fileName, "heat.mkv")
        XCTAssertEqual(movie.poster, DetailImageRef(key: LibraryFixtures.id(0x9999), role: .poster))
        XCTAssertEqual(movie.cast.map(\.name), ["Al Pacino", "Robert De Niro"])
        XCTAssertEqual(movie.cast.first?.role, "Role 1")
        XCTAssertEqual(movie.cast.first?.id, LibraryFixtures.id(9_000))
    }

    /// An older server does not know the question, and an answer for the account before is not shown to the next one.
    @MainActor
    func testTheServerSaysWhichSourcePlaysATitle() async throws {
        let fixture = LiveDataFixture()
        let heat = ItemKey(kind: .movie, media: fixture.heat.id.uppercased(), series: nil, library: fixture.sync.movies)
        let path = "api/v1/media/\(fixture.heat.id)/from"
        func answer() async -> PlaysFrom? { await fixture.records.playsFrom(heat) }
        let signedOut = await answer()
        XCTAssertNil(signedOut)
        XCTAssertEqual(fixture.json.paths(), [])

        fixture.data.follow(.ready(fixture.identity()))
        let older = await answer()
        XCTAssertNil(older)
        let request = try XCTUnwrap(fixture.json.requests.first)
        XCTAssertEqual(request.path, path)
        XCTAssertEqual(request.evidence, [])
        for (data, expected) in [(#"{"words":"From North TV"}"#, PlaysFrom(words: "From North TV")),
                                 (#"{"words":"North TV does not answer","is_away":true}"#,
                                  PlaysFrom(words: "North TV does not answer", isAway: true)),
                                 (#"{"words":null,"is_away":false}"#, PlaysFrom())] {
            fixture.json.answer(path, LookSample.answer(data))
            let said = await answer()
            XCTAssertEqual(said, expected)
        }

        fixture.json.held = [path]
        let late = Task { await answer() }
        await LibraryFixtures.settle { fixture.json.waitingCount == 1 }
        fixture.data.follow(.connecting(server: LibraryFixtures.server))
        fixture.data.follow(.ready(fixture.identity(account: "bob")))
        fixture.json.release()
        let other = await late.value
        XCTAssertNil(other)
    }

    /// Without the series archive, a series page fetches its one bundle; it is
    /// kept apart from the sync cache, so the next series sync starts empty.
    @MainActor
    func testASeriesRecordIsHydratedFromItsOneBundle() async throws {
        let fixture = LiveDataFixture()
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        let show = fixture.show
        let series = await fixture.records.record(for: ItemKey(kind: .series, media: show.id, series: nil,
                                                                library: fixture.sync.shows))
        guard case .loaded(.series(let detail, let seasons, let episodes), _) = series else {
            return XCTFail("Expected a series, got \(series)")
        }
        XCTAssertEqual(detail.title, "The Wire")
        XCTAssertEqual(detail.seasonCount, 2)
        XCTAssertEqual(seasons.map(\.number), [1, 0], "Specials last")
        XCTAssertEqual(seasons.map(\.title), ["Season 1", "Specials"])
        guard case .available(let list) = episodes else { return XCTFail("Expected episodes") }
        XCTAssertEqual(list.map { "\($0.seasonNumber).\($0.episodeNumber)" }, ["0.1", "1.1", "1.2"])
        XCTAssertEqual(fixture.server.fetchCount(fixture.sync.seriesFetchPath), 1)

        let episode = await fixture.records.record(for: ItemKey(kind: .episode, media: show.episodes[0].id,
                                                                 series: show.id, library: fixture.sync.shows))
        guard case .loaded(.episode(let value, let parent, let siblings), _) = episode else {
            return XCTFail("Expected an episode, got \(episode)")
        }
        XCTAssertEqual(value.title, "The Detail")
        XCTAssertEqual(parent?.id, show.id)
        XCTAssertEqual(siblings.map(\.episodeNumber), [1, 2])
        XCTAssertEqual(fixture.server.fetchCount(fixture.sync.seriesFetchPath), 1, "The memo answers the episode")

        await fixture.catalog.retrySync(BrowseLibrary(id: BrowseID(fixture.sync.shows)!, name: "Shows", kind: .series))
        XCTAssertEqual(try fixture.sync.cachedVersions(seriesSync: 0), [:], "Hydration never wrote the sync cache")
    }

    /// Items the data cannot place are missing, never guessed.
    @MainActor
    func testUnresolvedItemsAreRetryableAndForeignItemsAreMissing() async throws {
        let fixture = LiveDataFixture()
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        let unplaced = await fixture.records.record(for: ItemKey(kind: .movie, media: fixture.heat.id, series: nil,
                                                                  library: nil))
        guard case .failed = unplaced else { return XCTFail("Expected a retryable lookup failure, got \(unplaced)") }
        let foreign = await fixture.records.record(for: ItemKey(kind: .movie, media: fixture.heat.id, series: nil,
                                                                 library: LibraryFixtures.id(77)))
        guard case .loaded(.missing, _) = foreign else { return XCTFail("Expected missing, got \(foreign)") }
        let absent = await fixture.records.record(for: ItemKey(kind: .movie, media: LibraryFixtures.id(78), series: nil,
                                                                library: fixture.sync.movies))
        guard case .failed = absent else { return XCTFail("An unanswered lookup cannot establish deletion.") }
    }

    /// A refusal of content access withdraws what was read until the same
    /// scope is ready again; an outage the grant still covers keeps it.
    @MainActor
    func testARefusalOfAccessWithdrawsWhatWasReadUntilReadyAgain() async throws {
        let fixture = LiveDataFixture()
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        let heat = ItemKey(kind: .movie, media: fixture.heat.id, series: nil, library: fixture.sync.movies)

        fixture.data.follow(.failed(.unavailable(server: LibraryFixtures.server, cause: .unreachable, cachedContent: true,
                                                 retryAtUS: nil)))
        XCTAssertEqual(fixture.data.writeIdentity?.account, fixture.identity().account)
        let covered = await fixture.records.record(for: heat)
        guard case .loaded(.movie, _) = covered else { return XCTFail("The grant still covers the cache, got \(covered)") }

        fixture.data.follow(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
        XCTAssertNil(fixture.data.writeIdentity)
        XCTAssertNil(fixture.data.repository.bound)
        XCTAssertEqual(fixture.data.repository.state.libraries, [])
        let refused = await fixture.records.record(for: heat)
        if case .loaded(.movie, _) = refused { XCTFail("Nothing is served after a refusal") }
        let listed = await fixture.catalog.libraries()
        XCTAssertEqual(listed.libraries, [])
        let sent = fixture.server.requests.count

        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        XCTAssertEqual(Array(fixture.server.paths().suffix(from: sent)), ["api/v1/libraries", fixture.sync.movieSyncPath],
                       "The payloads stayed cached: the list and the selected library, nothing to fetch")
        let restored = await fixture.records.record(for: heat)
        guard case .loaded(.movie, _) = restored else { return XCTFail("Served again once ready, got \(restored)") }
    }

    /// Sign-out and another account purge the previous account's payloads;
    /// the owner's cache clear does too, and the bound account starts over.
    @MainActor
    func testSignOutAccountSwitchAndClearCachesPurge() async throws {
        let fixture = LiveDataFixture()
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        XCTAssertEqual(try fixture.sync.cachedVersions(movieSync: 0), [:])

        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        XCTAssertNil(fixture.data.scope)
        XCTAssertNil(fixture.data.writeIdentity)
        let signedOut = await fixture.catalog.libraries()
        XCTAssertEqual(signedOut.libraries, [])
        XCTAssertNotNil(signedOut.error)
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        XCTAssertEqual(try fixture.sync.cachedVersions(movieSync: 1), [:], "Signed out: nothing was kept")

        fixture.data.follow(.ready(fixture.identity(account: "bob")))
        XCTAssertEqual(fixture.data.writeIdentity?.account, "bob")
        await fixture.data.librariesReady()
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        XCTAssertEqual(try fixture.sync.cachedVersions(movieSync: 3), [:], "Another account purged alice's payloads")

        fixture.data.clearCaches(server: LibraryFixtures.server, account: nil)
        await fixture.data.librariesReady()
        XCTAssertEqual(try fixture.sync.cachedVersions(movieSync: 4), [:], "Cleared, then read again from nothing")
        XCTAssertEqual(fixture.data.repository.state.freshness, .fresh(itemCount: 1))
    }

    /// The live composition is inert until a session is ready: building it
    /// sends nothing, and it supplies a catalog, Home, detail records and
    /// detail watch state, so detail pages are available.
    @MainActor
    func testTheLiveCompositionSuppliesLibraryDataAndStaysInert() async throws {
        let runtime = FakeSessionRuntime()
        let composition = ClientComposition.live()
        XCTAssertEqual(composition.kind, .live)
        let data = composition.makeData(SessionModel(runtime: runtime))
        XCTAssertTrue(data.catalog is LiveLibraryCatalog)
        XCTAssertTrue(data.home is LiveHomeFeed)
        XCTAssertTrue(data.detailRecords is LiveDetailRecords)
        XCTAssertTrue(data.detailWatch is LiveDetailWatch)
        XCTAssertTrue(data.search is LiveSearch)
        XCTAssertNotNil(data.session)
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(runtime.calls, [])
    }

    /// The composed app on live data: the session's ready state binds Browse
    /// and the data, Libraries lists the account's libraries and says why no
    /// cards show (this server has no index service), and sign-out unbinds both.
    @MainActor
    func testTheComposedAppBrowsesLiveLibrariesThroughTheSession() async throws {
        let fixture = LiveDataFixture()
        let runtime = FakeSessionRuntime(state: .ready(fixture.identity()))
        let data = fixture.data
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil, restoreReader: nil,
            preferences: UserDefaultsPreferenceStore(suiteName: "ferrex.live-data.tests.\(UUID().uuidString)"),
            makeData: { _ in data.makeClientData() }))
        app.start()
        let browse = try XCTUnwrap(app.browse)
        XCTAssertNotNil(app.detail, "Records and watch state are both supplied")
        XCTAssertEqual(data.scope?.authority, fixture.identity().authority)
        await browse.library.loadIfNeeded()
        XCTAssertEqual(browse.library.phase, .ready)
        XCTAssertEqual(browse.library.libraries.map(\.name), ["Movies", "Shows"])
        XCTAssertEqual(browse.library.selectedLibrary?.kind, .movies)
        XCTAssertEqual(browse.library.controls.error, LiveLibraryIndex.unsupportedServer)
        XCTAssertEqual(browse.library.status.freshness, .fresh)

        runtime.publish(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        XCTAssertNil(data.scope)
        XCTAssertEqual(browse.library.phase, .unbound)
    }
}

/// A catalog snapshot read by a task the test does not await at once.
@MainActor
private final class SnapshotBox {
    var snapshot: LibraryCatalogSnapshot?
}

/// The live data over the fake server for alice: a movie library holding
/// Heat and a series library holding The Wire.
@MainActor
final class LiveDataFixture {
    let sync: LibrarySyncFixture
    let music = LibraryFixtures.id(5)
    /// The JSON reads (Home, the library index): nothing answered, so 404s.
    let json = FakeJSONServer()
    lazy var data = LiveClientData(transport: sync.server.transport(),
                                   send: { [json = self.json] request in try await json.send(request) }, store: sync.store)
    lazy var catalog = LiveLibraryCatalog(data: data)
    lazy var records = LiveDetailRecords(data: data)
    var server: FakeLibraryServer { sync.server }

    var heat: LibraryFixtures.Movie {
        LibraryFixtures.Movie(id: LibraryFixtures.id(10), library: sync.movies, title: "Heat", overview: " A heist. ",
                              genres: ["Crime", " ", "Drama"], poster: LibraryFixtures.id(0x9999),
                              cast: ["Al Pacino", "Robert De Niro"], file: "heat.mkv")
    }

    var show: LibraryFixtures.Series {
        let id = LibraryFixtures.id(20)
        let one = LibraryFixtures.id(21), specials = LibraryFixtures.id(22)
        return LibraryFixtures.Series(
            id: id, library: sync.shows, title: "The Wire",
            seasons: [.init(id: specials, number: 0, name: "Specials"), .init(id: one, number: 1)],
            episodes: [.init(id: LibraryFixtures.id(31), season: one, seasonNumber: 1, number: 2, name: "The Detail"),
                       .init(id: LibraryFixtures.id(30), season: one, seasonNumber: 1, number: 1, name: "The Target"),
                       .init(id: LibraryFixtures.id(32), season: specials, seasonNumber: 0, number: 1)])
    }

    init(store: LibraryCacheStore = LibraryCacheStore()) {
        sync = LibrarySyncFixture(store: store)
        server.libraries = [.init(id: sync.movies, name: "Movies", type: 0), .init(id: sync.shows, name: "Shows", type: 1)]
        server.movies[sync.movies] = [1: (1, [heat])]
        server.series[sync.shows] = [show.id: (1, show)]
    }

    func identity(account: AccountKey = "alice", permitted: [String]? = nil,
                  verifiedAt: String = "2026-12-05T00:00:00Z") -> NativeSessionIdentity {
        LibraryFixtures.identity(account: account, permitted: permitted ?? [sync.movies, sync.shows], verifiedAt: verifiedAt)
    }
}

extension FakeLibraryServer {
    func fetchCount(_ path: String) -> Int { count(path) }
}
