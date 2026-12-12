import Foundation
import FlatBuffers
import XCTest
import FerrexFoundation
@testable import FerrexClient

/// Library sync against the fake server's protocol, with Android's
/// `LibraryRepositoryTest` semantics: server-computed diffs, ordering,
/// resume, failures, coalescing and authority.
final class LibraryRepositoryTests: XCTestCase {
    /// The first sync fetches every batch in order; the next sends the cached
    /// versions, fetches only what changed and prunes what the server removed.
    @MainActor
    func testMovieSyncSendsCachedVersionsFetchesStaleAndPrunesDeletedBatches() async throws {
        let fixture = LibrarySyncFixture()
        let heat = fixture.movie(10, "Heat"), ronin = fixture.movie(11, "Ronin"), thief = fixture.movie(12, "Thief")
        fixture.server.movies[fixture.movies] = [3: (1, [thief]), 1: (1, [heat]), 2: (1, [ronin])]
        fixture.repository.bind(fixture.scope)

        let first = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        XCTAssertEqual(first.freshness, .fresh(itemCount: 3))
        XCTAssertEqual(first.movieAccessor?.batchIds, [1, 2, 3])
        XCTAssertEqual(try fixture.cachedVersions(movieSync: 0), [:])
        XCTAssertEqual(try fixture.fetchedBatches(), [[1], [2], [3]], "One batch per request, in batch order")

        let ronin2 = LibraryFixtures.Movie(id: ronin.id, library: fixture.movies, title: "Ronin (Director's Cut)")
        let collateral = fixture.movie(13, "Collateral")
        fixture.server.movies[fixture.movies] = [1: (1, [heat]), 2: (2, [ronin2]), 4: (1, [collateral])]
        let second = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        XCTAssertEqual(try fixture.cachedVersions(movieSync: 1), [1: 1, 2: 1, 3: 1])
        XCTAssertEqual(try fixture.fetchedBatches().suffix(2), [[2], [4]])
        XCTAssertEqual(second.freshness, .fresh(itemCount: 3))
        let accessor = try XCTUnwrap(second.movieAccessor)
        XCTAssertEqual(accessor.batchIds, [1, 2, 4])
        XCTAssertNil(accessor.movieById(thief.id), "Deleted batches are pruned")
        XCTAssertEqual(accessor.movieById(ronin.id)?.title, "Ronin (Director's Cut)")
        XCTAssertEqual(accessor.movieById(collateral.id.uppercased())?.title, "Collateral")
    }

    /// Offline, the cached library stays with a stale status; with nothing
    /// cached the failure is retryable.
    @MainActor
    func testAFailedSyncFallsBackToTheCacheAsStale() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.repository.bind(fixture.scope)
        fixture.server.errors[fixture.movieSyncPath] = .unreachable
        let empty = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        XCTAssertEqual(empty.freshness, .errorRetryable(message: "Network unavailable", classification: .retryable))

        fixture.server.errors = [:]
        _ = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        fixture.server.statuses[fixture.movieSyncPath] = 503
        let stale = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        XCTAssertEqual(stale.freshness, .staleOffline(message: "HTTP 503", itemCount: 1))
        XCTAssertNotNil(stale.movieAccessor?.movieById(fixture.movie(10, "Heat").id))
    }

    /// A batch answer that does not verify is not kept and fails the sync as
    /// an invalid response (Android publishes the parse error).
    @MainActor
    func testAnUnverifiableBatchIsNotKept() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.server.bodies[fixture.movieFetchPath] = Data(repeating: 0x41, count: 96)
        fixture.repository.bind(fixture.scope)
        let state = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        guard case .errorRetryable(_, .invalidResponse) = state.freshness else {
            return XCTFail("Expected an invalid response, got \(state.freshness)")
        }
        XCTAssertNil(state.movieAccessor)
        await fixture.repository.settled()
        let versions = await fixture.store.movieVersions(fixture.scope.partition, fixture.movies)
        XCTAssertEqual(versions, [:])
    }

    /// A batch the verifier refuses (here a newer server's media variant)
    /// fails the sync, but what is cached stays readable.
    @MainActor
    func testARefusedBatchKeepsTheCachedLibraryReadable() async throws {
        let fixture = LibrarySyncFixture()
        let heat = fixture.movie(10, "Heat"), ronin = fixture.movie(11, "Ronin")
        fixture.server.movies[fixture.movies] = [1: (1, [heat])]
        fixture.repository.bind(fixture.scope)
        _ = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)

        fixture.server.movies[fixture.movies] = [1: (1, [heat]), 2: (1, [ronin])]
        fixture.server.bodies[fixture.movieFetchPath] =
            LibraryFixtures.batchFetchResponse([(id: 2, version: 1, movies: [ronin])], unknownVariant: true)
        let state = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        guard case .errorRetryable(_, .invalidResponse) = state.freshness else {
            return XCTFail("Expected an invalid response, got \(state.freshness)")
        }
        XCTAssertNotNil(state.movieAccessor?.movieById(heat.id), "The cached batch stays readable")
        XCTAssertNil(state.movieAccessor?.movieById(ronin.id))
    }

    /// A chunk whose answer is larger than the session accepts is asked for
    /// again at half the size, which the rest of the sync keeps, so a library
    /// of long series completes without an oversized answer for every chunk.
    /// The answer here is over the endpoint's 32 MiB budget.
    @MainActor
    func testAnOversizedSeriesChunkHalvesTheChunkSize() async throws {
        let fixture = LibrarySyncFixture()
        let all = (0..<20).map { fixture.series(400 + $0) }
        fixture.server.series[fixture.shows] = Dictionary(uniqueKeysWithValues: all.map { ($0.id, (version: UInt64(1), series: $0)) })
        fixture.answerOversized { $0.count > 5 }
        fixture.repository.bind(fixture.scope)

        let state = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        XCTAssertEqual(state.freshness, .fresh(itemCount: 20))
        let requests = try fixture.fetchedSeries()
        XCTAssertEqual(requests.map(\.count), [16, 8, 4, 4, 4, 4, 4], "Halved until an answer fits, then kept")
        XCTAssertEqual(requests.filter { $0.count <= 5 }.flatMap { $0 }, all.map(\.id).sorted(), "In series order")
    }

    /// A series whose answer does not fit even alone is left out: the series
    /// after it are still fetched (at 16 again, since that series is what
    /// drove the size down) and the sync ends incomplete as an invalid
    /// response with it still to fetch.
    @MainActor
    func testASeriesTooLargeToFetchAloneIsLeftOut() async throws {
        let fixture = LibrarySyncFixture()
        let all = (0..<6).map { fixture.series(500 + $0) }.sorted { $0.id < $1.id }
        let large = all[1].id
        fixture.server.series[fixture.shows] = Dictionary(uniqueKeysWithValues: all.map { ($0.id, (version: UInt64(1), series: $0)) })
        fixture.answerOversized { $0.contains(large) }
        fixture.repository.bind(fixture.scope)

        let state = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        guard case .seriesCacheIncomplete(let progress) = state.freshness else {
            return XCTFail("Expected incomplete, got \(state.freshness)")
        }
        XCTAssertEqual(progress.classification, .invalidResponse)
        XCTAssertEqual(progress.failedBundleCount, 1)
        XCTAssertEqual(progress.remainingBundleIds, [large])
        XCTAssertEqual(progress.completedBundles, 5)
        XCTAssertFalse(progress.syncInProgress)
        XCTAssertEqual(state.seriesAccessor?.seriesIds, all.map(\.id).filter { $0 != large })
        XCTAssertEqual(try fixture.fetchedSeries().map(\.count), [6, 3, 1, 1, 4])
    }

    /// 40 series arrive in three chunks of at most 16, in series order, and a
    /// second sync with nothing changed fetches nothing.
    @MainActor
    func testLargeSeriesSyncFetchesBundlesInBoundedChunksInSeriesOrder() async throws {
        let fixture = LibrarySyncFixture()
        let all = (0..<40).map { fixture.series(100 + $0) }
        fixture.server.series[fixture.shows] = Dictionary(uniqueKeysWithValues: all.map { ($0.id, (version: UInt64(1), series: $0)) })
        fixture.repository.bind(fixture.scope)

        let state = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        XCTAssertEqual(state.freshness, .fresh(itemCount: 40))
        let chunks = try fixture.fetchedSeries()
        XCTAssertEqual(chunks.map(\.count), [16, 16, 8])
        XCTAssertEqual(chunks.flatMap { $0 }, all.map(\.id).sorted())

        let again = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        XCTAssertEqual(again.freshness, .fresh(itemCount: 40))
        XCTAssertEqual(try fixture.fetchedSeries().count, 3, "Nothing changed, nothing fetched")
        XCTAssertEqual(try fixture.cachedVersions(seriesSync: 1).count, 40)
    }

    /// A long series sync publishes progress after every chunk but reads its
    /// archive back only after chunks 1, 2, 4, 8, ...: after the third chunk
    /// the counts move on while the series shown stay those read after the
    /// second. 49 series take four chunks, the last after that third one.
    @MainActor
    func testALongSeriesSyncReadsItsArchiveBackOnlyAfterPowerOfTwoChunks() async throws {
        let fixture = LibrarySyncFixture()
        let all = (0..<49).map { fixture.series(600 + $0) }
        fixture.server.series[fixture.shows] = Dictionary(uniqueKeysWithValues: all.map { ($0.id, (version: UInt64(1), series: $0)) })
        let published = PublishedProgress()
        fixture.server.override = { request in
            guard request.path == fixture.seriesFetchPath,
                  case .seriesCacheIncomplete(let progress) = fixture.repository.state.freshness else { return nil }
            published.entries.append(.init(completed: progress.completedBundles,
                                           shown: fixture.repository.state.seriesAccessor?.seriesIds.count ?? 0,
                                           items: progress.itemCount, inProgress: progress.syncInProgress))
            return nil
        }
        fixture.repository.bind(fixture.scope)

        let state = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        XCTAssertEqual(try fixture.fetchedSeries().map(\.count), [16, 16, 16, 1])
        XCTAssertEqual(published.entries, [
            .init(completed: 0, shown: 0, items: 0, inProgress: true),
            .init(completed: 16, shown: 16, items: 16, inProgress: true),
            .init(completed: 32, shown: 32, items: 32, inProgress: true),
            .init(completed: 48, shown: 32, items: 32, inProgress: true),
        ], "What was published as each chunk went out")
        XCTAssertEqual(state.freshness, .fresh(itemCount: 49))
        XCTAssertEqual(state.seriesAccessor?.seriesIds, all.map(\.id).sorted())
    }

    /// A chunk that does not verify keeps the progress made; the next sync
    /// fetches only the bundles still missing.
    @MainActor
    func testATransientChunkFailurePreservesProgressAndRetriesOnlyMissingBundles() async throws {
        let fixture = LibrarySyncFixture()
        let all = (0..<40).map { fixture.series(200 + $0) }
        fixture.server.series[fixture.shows] = Dictionary(uniqueKeysWithValues: all.map { ($0.id, (version: UInt64(3), series: $0)) })
        // The second chunk answers bytes that do not verify.
        fixture.server.override = { request in
            guard request.path == fixture.seriesFetchPath, fixture.server.count(fixture.seriesFetchPath) == 2 else { return nil }
            return NativeResponse(status: 200, body: Data(repeating: 7, count: 128))
        }
        fixture.repository.bind(fixture.scope)

        let failed = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        guard case .seriesCacheIncomplete(let progress) = failed.freshness else {
            return XCTFail("Expected incomplete, got \(failed.freshness)")
        }
        XCTAssertEqual(progress.completedBundles, 16)
        XCTAssertEqual(progress.expectedBundles, 40)
        XCTAssertEqual(progress.remainingBundleIds.count, 24)
        XCTAssertEqual(progress.failedBundleCount, 16)
        XCTAssertEqual(progress.classification, .invalidResponse)
        XCTAssertFalse(progress.syncInProgress)
        XCTAssertEqual(failed.seriesAccessor?.seriesIds.count, 16, "What arrived stays usable")

        fixture.server.override = nil
        let resumed = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        XCTAssertEqual(resumed.freshness, .fresh(itemCount: 40))
        XCTAssertEqual(try fixture.cachedVersions(seriesSync: 1).count, 16, "The kept bundles are sent as cached")
        XCTAssertEqual(try fixture.fetchedSeries().suffix(2).map(\.count), [16, 8], "Only the 24 missing are fetched")
    }

    /// Deleted series are pruned; a changed version is fetched again.
    @MainActor
    func testSeriesSyncPrunesDeletedBundlesAndRefetchesChangedOnes() async throws {
        let fixture = LibrarySyncFixture()
        let a = fixture.series(300), b = fixture.series(301), c = fixture.series(302)
        fixture.server.series[fixture.shows] = [a.id: (1, a), b.id: (1, b), c.id: (1, c)]
        fixture.repository.bind(fixture.scope)
        _ = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)

        fixture.server.series[fixture.shows] = [a.id: (1, a), b.id: (2, b)]
        let state = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        XCTAssertEqual(state.freshness, .fresh(itemCount: 2))
        XCTAssertEqual(state.seriesAccessor?.seriesIds, [a.id, b.id])
        XCTAssertEqual(try fixture.fetchedSeries().last, [b.id])
        let versions = await fixture.store.seriesVersions(fixture.scope.partition, fixture.shows)
        XCTAssertEqual(versions, [a.id: 1, b.id: 2])
    }

    /// The list is read, a series library first in it is selected but its
    /// archive is not synced; a movie library first is synced.
    @MainActor
    func testRefreshDoesNotStartAFullSeriesSyncWhenSeriesIsTheFirstLibrary() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.libraries = [.init(id: fixture.shows, name: "Shows", type: 1),
                                    .init(id: fixture.movies, name: "Movies", type: 0)]
        fixture.repository.bind(fixture.scope)
        let state = await fixture.repository.refreshLibraries(fixture.scope, syncSeriesSelected: false)
        XCTAssertEqual(fixture.server.paths(), ["api/v1/libraries"])
        XCTAssertEqual(state.selectedLibraryId, fixture.shows)
        XCTAssertEqual(state.freshness, .empty)

        fixture.server.libraries.reverse()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        let movies = await fixture.repository.refreshLibraries(fixture.scope, selectedLibraryId: fixture.movies,
                                                               syncSeriesSelected: false)
        XCTAssertEqual(movies.freshness, .fresh(itemCount: 1))
        XCTAssertEqual(fixture.server.count(fixture.movieSyncPath), 1)
    }

    /// Only permitted libraries are listed. Offline the cached list is used;
    /// a 401, 403 or 404 drops everything shown for the authority.
    @MainActor
    func testTheLibraryListIsPermittedCachedAndDroppedOnRefusal() async throws {
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let fixture = LibrarySyncFixture()
        let hidden = LibraryFixtures.id(3), music = LibraryFixtures.id(4)
        let scope = LibraryFixtures.scope(permitted: [fixture.movies, fixture.shows, music])
        fixture.server.libraries = [.init(id: fixture.movies, name: "Movies", type: 0),
                                    .init(id: hidden, name: "Private", type: 0),
                                    .init(id: fixture.shows, name: "Shows", type: 1),
                                    .init(id: music, name: "Music", type: 9)]
        fixture.repository.bind(scope)
        let online = await fixture.repository.refreshLibraries(scope, syncSelected: false)
        XCTAssertEqual(online.libraries.map(\.id), [fixture.movies, fixture.shows, music])
        XCTAssertEqual(online.libraries.last?.kind, .unknown)

        fixture.server.errors["api/v1/libraries"] = .unreachable
        let offline = await fixture.repository.refreshLibraries(scope, syncSelected: false)
        XCTAssertEqual(offline.libraries.map(\.id), [fixture.movies, fixture.shows, music], "The cached list")

        fixture.server.errors = [:]
        fixture.server.statuses["api/v1/libraries"] = 403
        let refused = await fixture.repository.refreshLibraries(scope, syncSelected: false)
        XCTAssertEqual(refused.libraries, [])
        XCTAssertEqual(refused.freshness, .errorRetryable(message: "HTTP 403", classification: .authRequired))
        let lists = capture.events.filter { $0.phase == .libraryList }
        XCTAssertEqual(lists.map(\.outcome), [.completed, .cached, .failed])
        XCTAssertEqual(lists.map(\.use), [.first, .repeatUse, .repeatUse])
        let json = String(decoding: try JSONEncoder().encode(capture.events), as: UTF8.self)
        for value in [hidden, fixture.movies, "Private", "Music", "api/v1", "HTTP 403"] {
            XCTAssertFalse(json.localizedCaseInsensitiveContains(value))
        }
    }

    /// Two syncs of one library share one job: one sync request.
    @MainActor
    func testConcurrentSyncsOfOneLibraryCoalesce() async throws {
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let fixture = LibrarySyncFixture()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.server.held = [fixture.movieSyncPath]
        fixture.repository.bind(fixture.scope)
        let repository = fixture.repository, scope = fixture.scope, info = fixture.moviesInfo
        let first = Task { await repository.syncMovieLibrary(scope, info) }
        let second = Task { await repository.syncMovieLibrary(scope, info) }
        await LibraryFixtures.settle { fixture.server.waitingCount == 1 }
        for _ in 0..<20 { await Task.yield() }
        fixture.server.release()
        let (a, b) = await (first.value, second.value)
        XCTAssertEqual(a.freshness, .fresh(itemCount: 1))
        XCTAssertEqual(b.freshness, .fresh(itemCount: 1))
        XCTAssertEqual(fixture.server.count(fixture.movieSyncPath), 1)
        XCTAssertEqual(capture.events.map(\.phase), [.librarySync])
        XCTAssertEqual(capture.events.first?.outcome, .completed)
    }

    @MainActor
    func testAnOldSyncQueuedAtSignOutDoesNotConsumeTheNextSessionsTiming() async throws {
        let fixture = LibrarySyncFixture()
        let repository = fixture.repository, scope = fixture.scope, info = fixture.moviesInfo
        repository.bind(scope)
        let pending = Task { await repository.syncMovieLibrary(scope, info) }
        repository.unbind()
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        _ = await pending.value
        XCTAssertEqual(fixture.server.count(fixture.movieSyncPath), 0)
        XCTAssertTrue(capture.events.isEmpty)
    }

    /// Signing out while a batch is in flight: its answer is never kept or
    /// shown, and the next account starts empty.
    @MainActor
    func testSignOutDuringAFetchKeepsNothingForTheNextAccount() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.server.held = [fixture.movieFetchPath]
        fixture.repository.bind(fixture.scope)
        let repository = fixture.repository, scope = fixture.scope, info = fixture.moviesInfo
        let sync = Task { await repository.syncMovieLibrary(scope, info) }
        await LibraryFixtures.settle { fixture.server.waitingCount == 1 }

        repository.purge(server: LibraryFixtures.server, account: "alice")
        let bob = LibraryFixtures.scope(account: "bob", permitted: [fixture.movies])
        repository.bind(bob)
        fixture.server.release()
        let result = await sync.value
        XCTAssertNil(result.movieAccessor)
        XCTAssertNil(repository.state.movieAccessor)
        XCTAssertNotEqual(repository.state.scope, scope)
        await repository.settled()
        let bobs = await fixture.store.movieVersions(bob.partition, fixture.movies)
        XCTAssertEqual(bobs, [:])

        repository.bind(scope)
        await repository.settled()
        let alices = await fixture.store.movieVersions(scope.partition, fixture.movies)
        XCTAssertEqual(alices, [:], "The answer was neither kept nor survived the purge")
    }

    /// The owner's cache clear unbinds and binds the same scope again: a job
    /// it stopped mid-fetch stores and publishes nothing afterwards.
    @MainActor
    func testAJobStoppedByACacheClearKeepsNothing() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.server.held = [fixture.movieFetchPath]
        fixture.repository.bind(fixture.scope)
        let repository = fixture.repository, scope = fixture.scope, info = fixture.moviesInfo
        let sync = Task { await repository.syncMovieLibrary(scope, info) }
        await LibraryFixtures.settle { fixture.server.waitingCount == 1 }

        repository.purge(server: LibraryFixtures.server, account: nil)
        repository.bind(scope)
        fixture.server.release()
        _ = await sync.value
        XCTAssertNil(repository.state.scope, "Nothing of the stopped job was published")
        XCTAssertNil(repository.state.movieAccessor)
        await repository.settled()
        let versions = await fixture.store.movieVersions(scope.partition, fixture.movies)
        XCTAssertEqual(versions, [:], "Nothing of the stopped job was stored")
    }

    /// Partitions keep accounts apart: another account reads nothing of the
    /// first's cache and syncs from nothing, and admitting it drops the first's.
    @MainActor
    func testCacheScopesSeparateAccountsOnTheSameServer() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.repository.bind(fixture.scope)
        _ = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)

        let bob = LibraryFixtures.scope(account: "bob", permitted: [fixture.movies])
        fixture.repository.bind(bob)
        XCTAssertNil(fixture.repository.state.movieAccessor)
        let bobs = await fixture.repository.movies(bob, library: fixture.movies)
        XCTAssertNil(bobs, "Nothing of alice's is read under bob")
        _ = await fixture.repository.syncMovieLibrary(bob, fixture.moviesInfo)
        XCTAssertEqual(try fixture.cachedVersions(movieSync: 1), [:])

        fixture.repository.bind(fixture.scope)
        _ = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        XCTAssertEqual(try fixture.cachedVersions(movieSync: 2), [:], "Only the signed-in account's payloads are kept")
    }

    /// A new access grant is a new partition: the old grant's payloads are dropped.
    @MainActor
    func testANewGrantStartsFromAnEmptyPartition() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.repository.bind(fixture.scope)
        _ = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)

        let regranted = LibraryFixtures.scope(policy: 2, permitted: [fixture.movies, fixture.shows])
        XCTAssertNotEqual(regranted.partition, fixture.scope.partition)
        fixture.repository.bind(regranted)
        _ = await fixture.repository.syncMovieLibrary(regranted, fixture.moviesInfo)
        XCTAssertEqual(try fixture.cachedVersions(movieSync: 1), [:])

        fixture.repository.bind(fixture.scope)
        await fixture.repository.settled()
        let dropped = await fixture.store.movieVersions(fixture.scope.partition, fixture.movies)
        XCTAssertEqual(dropped, [:], "The older grant's partition was dropped")
    }

    /// Nothing is read for a library the grant does not permit.
    @MainActor
    func testAnUnpermittedLibraryIsNeverRequested() async throws {
        let fixture = LibrarySyncFixture()
        let scope = LibraryFixtures.scope(permitted: [fixture.shows])
        fixture.repository.bind(scope)
        let state = await fixture.repository.syncMovieLibrary(scope, fixture.moviesInfo)
        XCTAssertNil(state.scope)
        XCTAssertEqual(fixture.server.requests, [])
    }
}

/// What the repository had published each time a series fetch went out.
@MainActor
private final class PublishedProgress {
    struct Entry: Equatable {
        let completed: Int
        let shown: Int
        let items: Int
        let inProgress: Bool
    }

    var entries: [Entry] = []
}

/// One server, store and repository for alice on `LibraryFixtures.server`.
@MainActor
final class LibrarySyncFixture {
    let server = FakeLibraryServer()
    let store: LibraryCacheStore
    let movies = LibraryFixtures.id(1)
    let shows = LibraryFixtures.id(2)
    lazy var repository = LibraryRepository(transport: server.transport(), store: store)
    lazy var scope = LibraryFixtures.scope(permitted: [movies, shows])

    init(store: LibraryCacheStore = LibraryCacheStore()) {
        self.store = store
    }

    var moviesInfo: LibraryInfo { LibraryInfo(id: movies, name: "Movies", kind: .movies) }
    var showsInfo: LibraryInfo { LibraryInfo(id: shows, name: "Shows", kind: .series) }
    var movieSyncPath: String { "api/v1/libraries/\(movies)/movie-batches:sync" }
    var movieFetchPath: String { "api/v1/libraries/\(movies)/movie-batches:fetch" }
    var seriesSyncPath: String { "api/v1/libraries/\(shows)/series-bundles:sync" }
    var seriesFetchPath: String { "api/v1/libraries/\(shows)/series-bundles:fetch" }

    func movie(_ number: Int, _ title: String) -> LibraryFixtures.Movie {
        LibraryFixtures.Movie(id: LibraryFixtures.id(number), library: movies, title: title)
    }

    func series(_ number: Int) -> LibraryFixtures.Series {
        LibraryFixtures.Series(id: LibraryFixtures.id(number), library: shows, title: "Series \(number)")
    }

    func cachedVersions(movieSync index: Int) throws -> [UInt32: UInt64] {
        let request: ferrex_library_BatchSyncRequest = try FakeLibraryServer.root(body(movieSyncPath, index))
        var versions: [UInt32: UInt64] = [:]
        for entry in request.cachedVersions { versions[entry.batchId] = entry.version }
        return versions
    }

    func cachedVersions(seriesSync index: Int) throws -> [String: UInt64] {
        let request: ferrex_library_SeriesBundleSyncRequest = try FakeLibraryServer.root(body(seriesSyncPath, index))
        var versions: [String: UInt64] = [:]
        for entry in request.cachedVersions { versions[entry.seriesId.canonical] = entry.version }
        return versions
    }

    /// Answers every series fetch whose requested ids `tooLarge` accepts with
    /// one byte more than the endpoint's budget.
    func answerOversized(_ tooLarge: @escaping @MainActor ([String]) -> Bool) {
        let body = Data(count: LibraryEndpoint.seriesBundlesFetch(shows).budget + 1)
        let path = seriesFetchPath
        server.override = { request in
            guard request.path == path, case .flatBuffers(let data)? = request.body,
                  let parsed = try? FakeLibraryServer.root(data) as ferrex_library_SeriesBundleFetchRequest,
                  tooLarge(parsed.seriesIds.map(\.canonical)) else { return nil }
            return NativeResponse(status: 200, body: body)
        }
    }

    /// The batch ids of every movie fetch, in request order.
    func fetchedBatches() throws -> [[UInt32]] {
        try bodies(movieFetchPath).map { data in
            let request: ferrex_library_BatchFetchRequest = try FakeLibraryServer.root(data)
            return Array(request.batchIds)
        }
    }

    /// The series ids of every series fetch, in request order.
    func fetchedSeries() throws -> [[String]] {
        try bodies(seriesFetchPath).map { data in
            let request: ferrex_library_SeriesBundleFetchRequest = try FakeLibraryServer.root(data)
            return request.seriesIds.map(\.canonical)
        }
    }

    private func body(_ path: String, _ index: Int) throws -> Data {
        let all = bodies(path)
        guard all.indices.contains(index) else { throw NativeRequestError.undecodable }
        return all[index]
    }

    private func bodies(_ path: String) -> [Data] {
        server.requests.filter { $0.path == path }.compactMap { request in
            if case .flatBuffers(let data)? = request.body { return data }
            return nil
        }
    }
}
