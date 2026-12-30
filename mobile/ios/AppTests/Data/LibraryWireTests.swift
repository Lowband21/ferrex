import Foundation
import FlatBuffers
import XCTest
import FerrexConnectFfi
import FerrexFoundation
@testable import FerrexClient

/// The library family's FlatBuffers wire: request shapes as Android sends
/// them, one verified root per endpoint, byte budgets, and the values the
/// generated accessors would otherwise misread.
final class LibraryWireTests: XCTestCase {
    private let library = LibraryFixtures.id(1)

    func testSeriesCardUsesTheFilesInItsOwnBundle() throws {
        let id = LibraryFixtures.id
        let show = LibraryFixtures.Series(id: id(20), library: library, title: "Show", episodes: [
            .init(id: id(30), season: id(21), seasonNumber: 1, number: 1, video: (720, 14_000_000, 1_000)),
            .init(id: id(31), season: id(21), seasonNumber: 1, number: 2, video: (2160, 10_000_000, 2_000)),
            .init(id: id(32), season: id(21), seasonNumber: 1, number: 3, series: id(40), video: (4320, 60_000_000, 3_000)),
        ])
        func metadata(_ show: LibraryFixtures.Series) throws -> LibraryCardMetadata {
            let data = LibraryFixtures.seriesFetchResponse([(series: show, version: 1)])
            let cache = try SeriesLibraryAccessor(LibraryWire.seriesBundles(data, library: library))
            let series = try XCTUnwrap(cache.seriesById(show.id))
            return try XCTUnwrap(IndexCards.series(series, video: cache.video(for: series))?.libraryMetadata)
        }
        let card = try metadata(show)
        XCTAssertEqual(card.facts.resolution, 2160)
        XCTAssertEqual(card.facts.bitrate, 14_000_000)
        XCTAssertEqual(card.facts.fileSize, 3_000)
        XCTAssertEqual(card.caption(wide: true, genres: [])?.secondary, "Best 2160p · 3 KB total · Max 14 Mbps")
        var incomplete = show
        incomplete.episodes[0].video = nil
        let newer = try metadata(incomplete)
        XCTAssertNil(newer.facts.fileSize)
        XCTAssertEqual(newer.facts.bitrate, 10_000_000)
    }

    /// The schema stores the 16 RFC 4122 bytes in order (uuid::Uuid's order).
    func testUuidBytesArePinned() throws {
        let uuid = try XCTUnwrap(LibraryIdentity.flatBufferUuid("00112233-4455-6677-8899-AABBCCDDEEFF"))
        XCTAssertEqual([uuid.b0, uuid.b1, uuid.b2, uuid.b3, uuid.b4, uuid.b5, uuid.b6, uuid.b7,
                        uuid.b8, uuid.b9, uuid.b10, uuid.b11, uuid.b12, uuid.b13, uuid.b14, uuid.b15],
                       [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff])
        XCTAssertEqual(uuid.canonical, "00112233-4455-6677-8899-aabbccddeeff")
        XCTAssertNil(LibraryIdentity.flatBufferUuid("not-a-uuid"))
        XCTAssertEqual(LibraryIdentity.canonical(" 00112233-4455-6677-8899-AABBCCDDEEFF "), uuid.canonical)
    }

    /// Requests go through the session's seam: the path segments, FlatBuffers
    /// both ways, and a 403 counted as an access refusal.
    func testEndpointsBuildTheSeamsRequests() {
        XCTAssertEqual(LibraryEndpoint.libraries().request(),
                       NativeRequest(.get, path: "api/v1/libraries", accept: .flatBuffers,
                                     evidence: [.reachability, .accessRefusal]))
        let body = Data([1, 2, 3])
        XCTAssertEqual(LibraryEndpoint.movieBatchesSync(library).request(body: body),
                       NativeRequest(.post, path: "api/v1/libraries/\(library)/movie-batches:sync", body: .flatBuffers(body),
                                     accept: .flatBuffers, evidence: [.reachability, .accessRefusal]))
        XCTAssertEqual(LibraryEndpoint.movieBatchesFetch(library).path, "api/v1/libraries/\(library)/movie-batches:fetch")
        XCTAssertEqual(LibraryEndpoint.seriesBundlesSync(library).path, "api/v1/libraries/\(library)/series-bundles:sync")
        XCTAssertEqual(LibraryEndpoint.seriesBundlesFetch(library).path, "api/v1/libraries/\(library)/series-bundles:fetch")
        XCTAssertEqual(LibraryEndpoint.movieBatchesFetch(library).budget, 32 << 20, "The seam's own limit")
        XCTAssertEqual(LibraryEndpoint.libraries().budget, 4 << 20)
    }

    /// Cached versions are sent in batch order; series versions in id order,
    /// leaving out an id that is not a UUID (Android's builders).
    func testSyncRequestsCarryEveryCachedVersionInOrder() throws {
        let batches: ferrex_library_BatchSyncRequest = try FakeLibraryServer.root(
            LibraryWire.batchSyncRequest([9: 90, 2: 20, 5: 50]))
        XCTAssertEqual(batches.cachedVersions.map(\.batchId), [2, 5, 9])
        XCTAssertEqual(batches.cachedVersions.map(\.version), [20, 50, 90])

        let a = LibraryFixtures.id(0xa), b = LibraryFixtures.id(0xb)
        let series: ferrex_library_SeriesBundleSyncRequest = try FakeLibraryServer.root(
            LibraryWire.seriesBundleSyncRequest([b: 2, "bogus": 7, a: 1]))
        XCTAssertEqual(series.cachedVersions.map { $0.seriesId.canonical }, [a, b])
        XCTAssertEqual(series.cachedVersions.map(\.version), [1, 2])

        let fetch: ferrex_library_SeriesBundleFetchRequest = try FakeLibraryServer.root(
            LibraryWire.seriesBundleFetchRequest([b, a]))
        XCTAssertEqual(fetch.seriesIds.map(\.canonical), [b, a], "Fetch keeps the chunk's order")
        let batchFetch: ferrex_library_BatchFetchRequest = try FakeLibraryServer.root(LibraryWire.batchFetchRequest([7]))
        XCTAssertEqual(Array(batchFetch.batchIds), [7])
    }

    /// The kind is the byte the server sent. The generated accessor would read
    /// an unknown kind as Movies; it must never be synced as one.
    func testAnUnknownLibraryKindIsNeverReadAsMovies() throws {
        let movies = LibraryFixtures.id(1), shows = LibraryFixtures.id(2), future = LibraryFixtures.id(3)
        let data = LibraryFixtures.libraryList([
            .init(id: movies, name: "Movies", type: 0), .init(id: shows, name: "Shows", type: 1),
            .init(id: future, name: "Music", type: 7),
        ])
        let list: ferrex_library_LibraryList = try FakeLibraryServer.root(data)
        XCTAssertEqual(list.items[2].libraryType, .movies, "The generated accessor's fallback, which this guards against")
        XCTAssertEqual(try LibraryWire.libraries(data), [
            LibraryInfo(id: movies, name: "Movies", kind: .movies), LibraryInfo(id: shows, name: "Shows", kind: .series),
            LibraryInfo(id: future, name: "Music", kind: .unknown),
        ])
    }

    /// A verified name or title holding bytes that are not UTF-8 is read with
    /// a replacement character. The generated accessors are force-unwrapped
    /// and nil for such text, so reading through them would trap.
    func testTextThatIsNotUtf8IsReplacedNotTrappedOn() throws {
        let movies = LibraryFixtures.id(1)
        let list = LibraryFixtures.corrupting("Movies", in: LibraryFixtures.libraryList([.init(id: movies, name: "Movies", type: 0)]))
        XCTAssertEqual(try LibraryWire.libraries(list), [LibraryInfo(id: movies, name: "\u{FFFD}ovies", kind: .movies)])

        let movie = LibraryFixtures.Movie(id: LibraryFixtures.id(10), library: library, title: "Heat")
        let batch = LibraryFixtures.corrupting("Heat", in: LibraryFixtures.batchFetchResponse([(id: 1, version: 1, movies: [movie])]))
        let reference = try XCTUnwrap(MovieLibraryAccessor(LibraryWire.movieBatches(batch, library: library)).movieById(movie.id))
        XCTAssertEqual(DetailMapping.movie(reference).title, "\u{FFFD}eat")

        let show = LibraryFixtures.Series(id: LibraryFixtures.id(20), library: library, title: "Wire")
        let bundle = LibraryFixtures.corrupting("Wire", in: LibraryFixtures.seriesFetchResponse([(series: show, version: 1)]))
        let series = try XCTUnwrap(SeriesLibraryAccessor(LibraryWire.seriesBundles(bundle, library: library)).seriesById(show.id))
        XCTAssertEqual(DetailMapping.series(series).title, "\u{FFFD}ire")
    }

    /// The server's diff, read as sent: stale ids, deleted ids, and the versions
    /// of the stale ones.
    func testSyncPlansReadTheServersDiff() throws {
        let plan = try LibraryWire.movieBatchSyncPlan(
            LibraryFixtures.batchSyncResponse(stale: [3, 1], deleted: [8], versions: [1: 11, 3: 33]), library: library)
        XCTAssertEqual(plan, MovieBatchSyncPlan(staleBatchIds: [3, 1], deletedBatchIds: [8], serverVersions: [1: 11, 3: 33]))
        let a = LibraryFixtures.id(0xa), b = LibraryFixtures.id(0xb)
        let series = try LibraryWire.seriesBundleSyncPlan(
            LibraryFixtures.seriesSyncResponse(stale: [a], deleted: [b], versions: [a: 4]), library: library)
        XCTAssertEqual(series, SeriesBundleSyncPlan(staleSeriesIds: [a], deletedSeriesIds: [b], serverVersions: [a: 4]))
    }

    /// Truncated, oversized and wrong-root answers fail before any field is
    /// read; an unknown media variant fails the payload (the verifier refuses
    /// union cases outside the schema; Android skips that item).
    func testAnswersThatDoNotVerifyAreRefused() throws {
        let movie = LibraryFixtures.Movie(id: LibraryFixtures.id(10), library: library, title: "Heat")
        let good = LibraryFixtures.batchFetchResponse([(id: 1, version: 1, movies: [movie])])
        XCTAssertEqual(try LibraryWire.movieBatches(good, library: library, expecting: 1).map(\.batchId), [1])
        XCTAssertThrowsError(try LibraryWire.movieBatches(good.prefix(good.count / 2), library: library))
        XCTAssertThrowsError(try LibraryWire.movieBatches(Data([0, 0, 0, 0]), library: library)) { error in
            XCTAssertEqual(error as? LibraryWireError, .outsideBudget(bytes: 4, budget: 32 << 20))
        }
        XCTAssertThrowsError(try LibraryWire.libraries(Data(count: (4 << 20) + 1))) { error in
            XCTAssertEqual(error as? LibraryWireError, .outsideBudget(bytes: (4 << 20) + 1, budget: 4 << 20))
        }
        XCTAssertThrowsError(try LibraryWire.movieBatches(good, library: library, expecting: 2), "Another batch")
        XCTAssertThrowsError(try LibraryWire.movieBatches(
            LibraryFixtures.batchFetchResponse([(id: 1, version: 1, movies: [movie])], unknownVariant: true), library: library))
        // A sync plan is not a fetch answer.
        XCTAssertThrowsError(try LibraryWire.movieBatches(
            LibraryFixtures.batchSyncResponse(stale: [1], deleted: [], versions: [1: 1]), library: library))
    }

    /// An answer in a `Data` slice that starts at an unaligned address still
    /// verifies: it is copied before the verifier checks addresses.
    func testAnUnalignedSliceStillVerifies() throws {
        let movie = LibraryFixtures.Movie(id: LibraryFixtures.id(10), library: library, title: "Heat")
        let good = LibraryFixtures.batchFetchResponse([(id: 1, version: 1, movies: [movie])])
        let padded = Data([0, 0, 0]) + good + Data(repeating: 0, count: 64)
        let slice = padded[3..<(3 + good.count)]
        XCTAssertEqual(try LibraryWire.movieBatches(Data(slice), library: library).count, 1)
        XCTAssertEqual(try LibraryWire.movieBatches(slice, library: library).count, 1)
    }

    /// A fetched chunk must hold exactly the requested series, once each.
    func testAFetchedChunkMustMatchTheRequestedSeries() throws {
        let a = LibraryFixtures.Series(id: LibraryFixtures.id(0xa), library: library, title: "A")
        let b = LibraryFixtures.Series(id: LibraryFixtures.id(0xb), library: library, title: "B")
        let both = LibraryFixtures.seriesFetchResponse([(series: b, version: 1), (series: a, version: 1)])
        XCTAssertEqual(try LibraryWire.requestedSeriesBundles(both, library: library, requested: [a.id, b.id]).map(\.seriesId),
                       [a.id, b.id])
        XCTAssertThrowsError(try LibraryWire.requestedSeriesBundles(both, library: library, requested: [a.id]), "unexpected")
        XCTAssertThrowsError(try LibraryWire.requestedSeriesBundles(
            LibraryFixtures.seriesFetchResponse([(series: a, version: 1)]), library: library, requested: [a.id, b.id]))
        XCTAssertThrowsError(try LibraryWire.requestedSeriesBundles(
            LibraryFixtures.seriesFetchResponse([(series: a, version: 1), (series: a, version: 2)]), library: library,
            requested: [a.id]), "duplicate")
    }

    /// Android's retry classification, exactly.
    func testRetryClassificationIsExact() {
        let cases: [(Int, LibraryRetryClassification)] = [
            (401, .authRequired), (403, .authRequired), (404, .notFound), (408, .retryable), (409, .retryable),
            (425, .retryable), (429, .retryable), (500, .retryable), (503, .retryable), (599, .retryable),
            (400, .notRetryable), (410, .notRetryable),
        ]
        for (code, expected) in cases {
            XCTAssertEqual(LibrarySyncFailure.http(code: code, message: "HTTP \(code)").classification, expected, "\(code)")
        }
        XCTAssertEqual(LibrarySyncFailure.network("x").classification, .retryable)
        XCTAssertEqual(LibrarySyncFailure.parse("x").classification, .invalidResponse)
        XCTAssertEqual(LibrarySyncFailure.emptyBody.classification, .invalidResponse)
        XCTAssertEqual(LibrarySyncFailure.oversized("x").classification, .invalidResponse)
        XCTAssertEqual(NativeLibrarySyncTransport.failure(.stale), .network("The session changed"))
        // The session's own limit is what halves a series chunk in the
        // product (the endpoint's budget is the same 32 MiB, checked later).
        XCTAssertEqual(NativeLibrarySyncTransport.failure(.tooLarge),
                       .oversized("The server's answer was larger than the session accepts"))
    }

    /// An error the seam throws keeps its meaning through the transport's
    /// typed catch. Here the inert runtime throws it from inside FerrexClient;
    /// TestBundleLinkageTests covers one that test code throws.
    @MainActor
    func testAnErrorTheSeamThrowsKeepsItsMeaning() async throws {
        let runtime = InertSessionRuntime()
        let transport = NativeLibrarySyncTransport(send: { request in try await runtime.send(request) })
        let answer = try await transport.fetchLibraries()
        XCTAssertEqual(answer, .failure(.network("The session is not ready")))
    }
}
