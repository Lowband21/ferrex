import Foundation
import XCTest
import FerrexFoundation
@testable import FerrexClient

/// The bounded library cache on disk (in a temporary folder): it survives a
/// relaunch, keeps accounts apart, rebuilds what no longer verifies, and stays
/// within its storage and memory bounds.
final class LibraryCacheStoreTests: XCTestCase {
    private var folders: [URL] = []

    override func tearDown() {
        for folder in folders { try? FileManager.default.removeItem(at: folder) }
        folders = []
        super.tearDown()
    }

    /// A relaunch reads the cached library back: offline it is shown as
    /// stale, online the sync sends its versions and fetches nothing.
    @MainActor
    func testTheCacheSurvivesARelaunch() async throws {
        let folder = try temporaryFolder()
        let first = LibrarySyncFixture(store: LibraryCacheStore(directory: folder))
        first.server.movies[first.movies] = [1: (1, [first.movie(10, "Heat")])]
        first.repository.bind(first.scope)
        _ = await first.repository.syncMovieLibrary(first.scope, first.moviesInfo)

        let relaunched = LibrarySyncFixture(store: LibraryCacheStore(directory: folder))
        relaunched.server.movies = first.server.movies
        relaunched.server.errors[relaunched.movieSyncPath] = .unreachable
        relaunched.repository.bind(relaunched.scope)
        let offline = await relaunched.repository.syncMovieLibrary(relaunched.scope, relaunched.moviesInfo)
        XCTAssertEqual(offline.freshness, .staleOffline(message: "Network unavailable", itemCount: 1))
        XCTAssertEqual(offline.movieAccessor?.movieById(relaunched.movie(10, "Heat").id)?.title, "Heat")

        relaunched.server.errors = [:]
        let online = await relaunched.repository.syncMovieLibrary(relaunched.scope, relaunched.moviesInfo)
        XCTAssertEqual(online.freshness, .fresh(itemCount: 1))
        XCTAssertEqual(try relaunched.cachedVersions(movieSync: 1), [1: 1])
        XCTAssertEqual(relaunched.server.count(relaunched.movieFetchPath), 0)
    }

    /// Another account reads nothing of the first's: admitting it removes the
    /// first account's folder; signing out removes the second's.
    @MainActor
    func testAnotherAccountNeverReadsTheFirstAccountsFiles() async throws {
        let folder = try temporaryFolder()
        let fixture = LiveDataFixture(store: LibraryCacheStore(directory: folder))
        fixture.data.follow(.ready(fixture.identity()))
        await fixture.data.librariesReady()
        XCTAssertEqual(try accounts(in: folder), 1)

        let store = fixture.sync.store
        let bob = LibraryScope(fixture.identity(account: "bob"))
        await store.admit(bob.partition)
        let bobsView = await store.movies(bob.partition, fixture.sync.movies)
        XCTAssertNil(bobsView.accessor, "Nothing of alice's is read under bob")
        XCTAssertEqual(try accounts(in: folder), 0, "Admitting bob removed alice's folder")

        fixture.data.follow(.ready(fixture.identity(account: "bob")))
        await fixture.data.librariesReady()
        await fixture.data.repository.settled()
        XCTAssertEqual(try accounts(in: folder), 1)
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        await fixture.data.repository.settled()
        XCTAssertEqual(try payloads(in: folder), [], "Signing out removed bob's")
    }

    /// The cache outlives the process: a later launch that is signed out, or
    /// whose login expired, purges the server's payloads without ever seeing
    /// that account ready; and admitting an account on another server removes
    /// the first server's.
    @MainActor
    func testALaterLaunchPurgesWhatAnEarlierOneLeft() async throws {
        let folder = try temporaryFolder()
        func leaveAlicesLibrary() async {
            let earlier = LiveDataFixture(store: LibraryCacheStore(directory: folder))
            earlier.data.follow(.ready(earlier.identity()))
            await earlier.data.librariesReady()
        }

        await leaveAlicesLibrary()
        XCTAssertFalse(try payloads(in: folder).isEmpty)
        let signedOut = LiveDataFixture(store: LibraryCacheStore(directory: folder))
        signedOut.data.follow(.signedOut(server: LibraryFixtures.server, reason: .noSession))
        await signedOut.data.repository.settled()
        XCTAssertEqual(try payloads(in: folder), [], "Signed out at launch")
        XCTAssertEqual(signedOut.server.requests, [])

        await leaveAlicesLibrary()
        let expired = LiveDataFixture(store: LibraryCacheStore(directory: folder))
        expired.data.follow(.expired(server: LibraryFixtures.server))
        await expired.data.repository.settled()
        XCTAssertEqual(try payloads(in: folder), [], "Expired at launch")

        await leaveAlicesLibrary()
        let elsewhere = LiveDataFixture(store: LibraryCacheStore(directory: folder))
        elsewhere.data.follow(.ready(LibraryFixtures.identity(server: "https://other.example",
                                                              permitted: [elsewhere.sync.movies, elsewhere.sync.shows])))
        await elsewhere.data.librariesReady()
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder.appending(path: "v1").path).count, 1,
                       "Only the signed-in server's folder remains")
    }

    /// A payload that no longer verifies is quarantined and fetched again in
    /// the same sync, rather than read or crashed on.
    @MainActor
    func testACorruptPayloadIsQuarantinedAndFetchedAgain() async throws {
        let folder = try temporaryFolder()
        let first = LibrarySyncFixture(store: LibraryCacheStore(directory: folder))
        first.server.movies[first.movies] = [1: (1, [first.movie(10, "Heat")]), 2: (1, [first.movie(11, "Ronin")])]
        first.repository.bind(first.scope)
        _ = await first.repository.syncMovieLibrary(first.scope, first.moviesInfo)
        let blob = try XCTUnwrap(try payloads(in: folder).first { $0.lastPathComponent == "batch-1.fb" })
        try Data(repeating: 0x5a, count: 256).write(to: blob)

        let relaunched = LibrarySyncFixture(store: LibraryCacheStore(directory: folder))
        relaunched.server.movies = first.server.movies
        relaunched.repository.bind(relaunched.scope)
        let state = await relaunched.repository.syncMovieLibrary(relaunched.scope, relaunched.moviesInfo)
        XCTAssertEqual(state.freshness, .fresh(itemCount: 2))
        XCTAssertEqual(try relaunched.cachedVersions(movieSync: 0), [2: 1], "The corrupt batch is no longer claimed")
        XCTAssertEqual(try relaunched.fetchedBatches(), [[1]])
        XCTAssertEqual(try payloads(in: folder).filter { $0.path.contains("/quarantine/") }.count, 1)
    }

    /// An unreadable manifest drops its library, which is then synced from nothing.
    @MainActor
    func testAnUnreadableManifestDropsItsLibrary() async throws {
        let folder = try temporaryFolder()
        let first = LibrarySyncFixture(store: LibraryCacheStore(directory: folder))
        first.server.movies[first.movies] = [1: (1, [first.movie(10, "Heat")])]
        first.repository.bind(first.scope)
        _ = await first.repository.syncMovieLibrary(first.scope, first.moviesInfo)
        let manifest = try XCTUnwrap(try files(in: folder).first { $0.lastPathComponent == "manifest.json" })
        try Data("{not json".utf8).write(to: manifest)

        let relaunched = LibrarySyncFixture(store: LibraryCacheStore(directory: folder))
        relaunched.server.movies = first.server.movies
        relaunched.repository.bind(relaunched.scope)
        let state = await relaunched.repository.syncMovieLibrary(relaunched.scope, relaunched.moviesInfo)
        XCTAssertEqual(state.freshness, .fresh(itemCount: 1))
        XCTAssertEqual(try relaunched.cachedVersions(movieSync: 0), [:])
        XCTAssertEqual(try relaunched.fetchedBatches(), [[1]])
    }

    /// Stored payloads stay within the storage bound: the least recently used
    /// library is evicted whole, and the next sync of it starts from nothing.
    @MainActor
    func testStorageStaysWithinItsBoundByEvictingTheLeastRecentlyUsedLibrary() async throws {
        let probe = LibrarySyncFixture()
        let libraries = (1...3).map { LibraryFixtures.id(500 + $0) }
        func fill(_ fixture: LibrarySyncFixture) {
            for (index, library) in libraries.enumerated() {
                fixture.server.movies[library] = [1: (1, [LibraryFixtures.Movie(id: LibraryFixtures.id(600 + index),
                                                                                 library: library, title: "Film")])]
            }
        }
        fill(probe)
        let probeScope = LibraryFixtures.scope(permitted: libraries)
        probe.repository.bind(probeScope)
        _ = await probe.repository.syncMovieLibrary(probeScope, LibraryInfo(id: libraries[0], name: "One", kind: .movies))
        let one = await probe.store.measures().storedBytes
        XCTAssertGreaterThan(one, 0)

        let folder = try temporaryFolder()
        let budget = LibraryCacheBudget(storageBytes: one * 2 + one / 2, memoryBytes: 64 << 20)
        let fixture = LibrarySyncFixture(store: LibraryCacheStore(directory: folder, budget: budget))
        fill(fixture)
        let scope = LibraryFixtures.scope(permitted: libraries)
        fixture.repository.bind(scope)
        for (index, library) in libraries.enumerated() {
            let state = await fixture.repository.syncMovieLibrary(scope, LibraryInfo(id: library, name: "L\(index)", kind: .movies))
            XCTAssertEqual(state.freshness, .fresh(itemCount: 1))
        }
        let stored = await fixture.store.measures().storedBytes
        XCTAssertLessThanOrEqual(stored, budget.storageBytes)
        let evicted = await fixture.store.movieVersions(scope.partition, libraries[0])
        let kept = await fixture.store.movieVersions(scope.partition, libraries[2])
        XCTAssertEqual(evicted, [:], "The least recently used library was evicted")
        XCTAssertEqual(kept, [1: 1])

        // A relaunch measures the same bound from what is on disk.
        let relaunched = LibraryCacheStore(directory: folder, budget: budget)
        let measured = await relaunched.measures().storedBytes
        XCTAssertLessThanOrEqual(measured, budget.storageBytes)
    }

    /// An answer larger than the whole cache is not kept and says why.
    @MainActor
    func testAnAnswerLargerThanTheWholeCacheIsRefused() async throws {
        let fixture = LibrarySyncFixture(store: LibraryCacheStore(budget: LibraryCacheBudget(storageBytes: 64, memoryBytes: 64)))
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.repository.bind(fixture.scope)
        let state = await fixture.repository.syncMovieLibrary(fixture.scope, fixture.moviesInfo)
        guard case .errorRetryable(let message, .notRetryable) = state.freshness else {
            return XCTFail("Expected a refusal, got \(state.freshness)")
        }
        XCTAssertTrue(message.contains("larger than the library cache allows"), message)
        let stored = await fixture.store.measures().storedBytes
        XCTAssertEqual(stored, 0)
    }

    /// Snapshots kept for reuse stay within the memory bound; the latest stays.
    @MainActor
    func testSnapshotsKeptForReuseStayWithinTheMemoryBound() async throws {
        let fixture = LibrarySyncFixture(store: LibraryCacheStore(budget: LibraryCacheBudget(storageBytes: 1 << 20, memoryBytes: 1)))
        let other = LibraryFixtures.id(3)
        let scope = LibraryFixtures.scope(permitted: [fixture.movies, other])
        fixture.server.movies[fixture.movies] = [1: (1, [fixture.movie(10, "Heat")])]
        fixture.server.movies[other] = [1: (1, [LibraryFixtures.Movie(id: LibraryFixtures.id(11), library: other, title: "Ronin")])]
        fixture.repository.bind(scope)
        _ = await fixture.repository.syncMovieLibrary(scope, fixture.moviesInfo)
        _ = await fixture.repository.syncMovieLibrary(scope, LibraryInfo(id: other, name: "Other", kind: .movies))
        let measures = await fixture.store.measures()
        XCTAssertEqual(measures.memoizedSnapshots, 1)
        let reread = await fixture.repository.movies(scope, library: fixture.movies)
        XCTAssertNotNil(reread?.movieById(fixture.movie(10, "Heat").id), "Dropped snapshots are read again from storage")
    }

    // MARK: Helpers

    private func temporaryFolder() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appending(path: "LibraryCacheStoreTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        folders.append(url)
        return url
    }

    private func files(in folder: URL) throws -> [URL] {
        guard let walk = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: [.isRegularFileKey]) else {
            return []
        }
        var found: [URL] = []
        for case let url as URL in walk {
            if try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true { found.append(url) }
        }
        return found
    }

    private func payloads(in folder: URL) throws -> [URL] {
        try files(in: folder).filter { $0.pathExtension == "fb" }
    }

    /// Account folders under the one server's folder.
    private func accounts(in folder: URL) throws -> Int {
        let servers = try FileManager.default.contentsOfDirectory(atPath: folder.appending(path: "v1").path)
        return try servers.reduce(0) { total, server in
            total + (try FileManager.default.contentsOfDirectory(atPath: folder.appending(path: "v1/\(server)").path).count)
        }
    }
}
