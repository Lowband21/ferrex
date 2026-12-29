import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// The server's own bytes (`LibraryGoldens`, written by the Rust encoder its
/// handlers call, from the inputs in
/// crates/ferrex-flatbuffers/src/ios_library_goldens.rs) read through the
/// production transport, sync, cache (in memory) and detail mapping. The
/// other library tests build their answers with the Swift builders; these pin
/// the client to what the server actually writes.
final class LibraryGoldenTests: XCTestCase {
    private let movies = LibraryFixtures.id(0x1)
    private let shows = LibraryFixtures.id(0x2)
    private let heat = LibraryFixtures.id(0x101)
    private let amelie = LibraryFixtures.id(0x102)
    private let wire = LibraryFixtures.id(0x201)
    private let shogun = LibraryFixtures.id(0x202)

    /// The list in the server's order; the Movies kind is the schema default,
    /// which the encoder leaves out, so it is read from an absent slot.
    func testTheServersLibraryListAndSyncPlansRead() throws {
        XCTAssertEqual(try LibraryWire.libraries(LibraryGoldens.libraryList),
                       [LibraryInfo(id: movies, name: "Movies", kind: .movies),
                        LibraryInfo(id: shows, name: "Shows", kind: .series)])
        XCTAssertEqual(try LibraryWire.movieBatchSyncPlan(LibraryGoldens.movieBatchSync, library: movies),
                       MovieBatchSyncPlan(staleBatchIds: [1], deletedBatchIds: [9], serverVersions: [1: 3]))
        XCTAssertEqual(try LibraryWire.seriesBundleSyncPlan(LibraryGoldens.seriesBundleSync, library: shows),
                       SeriesBundleSyncPlan(staleSeriesIds: [wire, shogun], deletedSeriesIds: [LibraryFixtures.id(0x2ff)],
                                            serverVersions: [wire: 5, shogun: 1]))
    }

    /// A refresh lists the libraries, syncs Movies (first) from the server's
    /// batch and reads both movies into detail records.
    @MainActor
    func testAMovieLibrarySyncsFromTheServersBytesIntoDetails() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.bodies = ["api/v1/libraries": LibraryGoldens.libraryList,
                                 fixture.movieSyncPath: LibraryGoldens.movieBatchSync,
                                 fixture.movieFetchPath: LibraryGoldens.movieBatchFetch]
        fixture.repository.bind(fixture.scope)

        let state = await fixture.repository.refreshLibraries(fixture.scope)
        XCTAssertEqual(state.libraries.map(\.id), [movies, shows])
        XCTAssertEqual(state.freshness, .fresh(itemCount: 2))
        XCTAssertEqual(try fixture.fetchedBatches(), [[1]])
        let accessor = try XCTUnwrap(state.movieAccessor)
        let movie = try XCTUnwrap(accessor.movieById(heat).map(DetailMapping.movie))
        XCTAssertEqual(movie, heatRecord)
        XCTAssertEqual(accessor.movieById(amelie).map(DetailMapping.movie), amelieRecord)

        // The cache contains provider references to Collateral and Thief
        // but neither has a local destination in this two-film library.
        let harness = DetailHarness([.loaded(.movie(movie), freshness: .fresh)])
        let model = harness.model(ItemKey(kind: .movie, media: heat, series: nil, library: movies))
        await model.load()
        XCTAssertEqual(model.rails.map(\.kind), [.cast, .crew])
        XCTAssertTrue(model.rails.flatMap(\.items).allSatisfy { !["Collateral", "Thief"].contains($0.title) })
    }

    /// A series library syncs from the server's chunk; the series, its seasons
    /// and episodes read as detail records, and a series with no seasons says
    /// its episodes are unavailable.
    @MainActor
    func testASeriesLibrarySyncsFromTheServersBytesIntoDetails() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.bodies = [fixture.seriesSyncPath: LibraryGoldens.seriesBundleSync,
                                 fixture.seriesFetchPath: LibraryGoldens.seriesBundleFetch]
        fixture.repository.bind(fixture.scope)

        let state = await fixture.repository.syncSeriesLibrary(fixture.scope, fixture.showsInfo)
        XCTAssertEqual(state.freshness, .fresh(itemCount: 7), "The Wire: 1 + 2 seasons + 3 episodes; Shōgun: 1")
        XCTAssertEqual(try fixture.fetchedSeries(), [[wire, shogun]])
        let accessor = try XCTUnwrap(state.seriesAccessor)
        XCTAssertEqual(DetailMapping.record(.series, wire, in: accessor), wireRecord)
        XCTAssertEqual(DetailMapping.record(.season, seasonOne.id, in: accessor),
                       .season(seasonOne, series: wireSeries, episodes: [target, detail]))
        // The selected premiere can offer Story from the cached first
        // season, while the sibling rail still contains season two only.
        var premiere = ebbTide
        premiere.hasEarlierSeasonForStory = true
        XCTAssertEqual(DetailMapping.record(.episode, ebbTide.id, in: accessor),
                       .episode(premiere, series: wireSeries, siblings: [ebbTide]))
        XCTAssertEqual(DetailMapping.record(.series, shogun, in: accessor),
                       .series(DetailSeries(id: shogun, library: shows, title: "Shōgun", tmdbID: 126_308), seasons: [],
                               episodes: .unavailable(message: "Episodes unavailable for this series bundle. Retry episodes to refresh the current per-series cache root.")))
    }

    /// A detail page's own read of one series' bundle (outside the sync
    /// cache) decodes the server's single-series answer the same way.
    @MainActor
    func testADetailPagesSeriesReadDecodesTheServersBundle() async throws {
        let fixture = LibrarySyncFixture()
        fixture.server.bodies = [fixture.seriesFetchPath: LibraryGoldens.seriesBundleFetchOne]
        fixture.repository.bind(fixture.scope)

        let answer = await fixture.repository.hydratedSeries(fixture.scope, library: shows, seriesId: wire)
        guard case .success(let accessor)? = answer else { return XCTFail("Expected the bundle, got \(String(describing: answer))") }
        XCTAssertEqual(try fixture.fetchedSeries(), [[wire]])
        XCTAssertEqual(DetailMapping.record(.series, wire, in: accessor), wireRecord)
    }

    // MARK: What the inputs read as

    private func image(_ number: Int, _ role: DetailImageRef.Role) -> DetailImageRef {
        DetailImageRef(key: LibraryFixtures.id(number), role: role)
    }

    /// The generator's `file(n, …)`: id `0x700 + n`, and the scan facts it
    /// writes for every file (50 minutes of H.264 with AAC, SDR).
    private func goldenFile(_ number: Int, _ name: String) -> DetailPlaybackFile {
        DetailPlaybackFile(id: LibraryFixtures.id(0x700 + number), fileName: name, videoCodec: "h264", audioCodec: "aac",
                           colorTransfer: nil, durationSeconds: 3_000)
    }

    private func actor(_ number: Int, _ name: String, _ character: String) -> DetailCredit {
        DetailCredit(id: LibraryFixtures.id(0x900 + number), name: name, role: character, department: "Acting",
                     profile: image(0xa00 + number, .profile), personID: Int64(7_000 + number))
    }

    private var heatRecord: DetailMovie {
        DetailMovie(id: heat, library: movies, title: "Heat", tagline: "A Los Angeles crime saga",
                    overview: "A heist crew.", releaseDate: "1995-12-15", runtimeMinutes: 170, contentRating: "R",
                    voteAverage: 8.25, genres: ["Crime", "Drama"], status: "Released", tmdbID: 949,
                    fileName: "Heat (1995).mkv", file: goldenFile(1, "Heat (1995).mkv"), poster: image(0xb01, .poster),
                    backdrop: image(0xb02, .backdrop),
                    cast: [actor(1, "Al Pacino", "Vincent Hanna"), actor(2, "Robert De Niro", "Neil McCauley")],
                    crew: [DetailCredit(id: "crew-credit-1", name: "Michael Mann", role: "Director", department: "Directing", personID: 8_001)],
                    recommendations: [DetailRelatedTitle(tmdbID: 1_100, title: "Collateral")],
                    similar: [DetailRelatedTitle(tmdbID: 1_200, title: "Thief")])
    }

    /// A blank overview is absent; the title is decoded as UTF-8.
    private var amelieRecord: DetailMovie {
        DetailMovie(id: amelie, library: movies, title: "Amélie", tmdbID: 194, fileName: "Amelie.mkv",
                    file: goldenFile(2, "Amelie.mkv"))
    }

    private var wireSeries: DetailSeries {
        DetailSeries(id: wire, library: shows, title: "The Wire", tagline: "Listen carefully",
                     overview: "Baltimore, told from both sides.", firstAirDate: "2002-06-02", lastAirDate: "2008-03-09",
                     seasonCount: 2, episodeCount: 3, contentRating: "TV-MA", voteAverage: 8.75, genres: ["Crime", "Drama"],
                     status: "Ended", inProduction: false, tmdbID: 1_438, poster: image(0xb11, .poster),
                     cast: [actor(4, "Dominic West", "Jimmy McNulty")],
                     crew: [DetailCredit(id: "crew-credit-3", name: "David Simon", role: "Creator", department: "Writing", personID: 8_003)],
                     recommendations: [DetailRelatedTitle(tmdbID: 1_300, title: "The Corner")])
    }

    private var seasonOne: DetailSeason {
        DetailSeason(id: LibraryFixtures.id(0x211), number: 1, title: "Season 1", overview: "Season 1 overview",
                     airDate: "2002-06-02", episodeCount: 2, runtimeMinutes: 58, poster: image(0xe11, .poster))
    }

    private var seasonTwo: DetailSeason {
        DetailSeason(id: LibraryFixtures.id(0x212), number: 2, title: "Season 2", overview: "Season 2 overview",
                     airDate: "2003-06-02", episodeCount: 1, runtimeMinutes: 58, poster: image(0xe12, .poster))
    }

    private func episode(_ number: Int, season: Int, _ seasonNumber: UInt32, _ episodeNumber: UInt32,
                         _ title: String) -> DetailEpisode {
        DetailEpisode(id: LibraryFixtures.id(number), library: shows, series: wire, season: LibraryFixtures.id(season),
                      seasonNumber: seasonNumber, episodeNumber: episodeNumber, title: title,
                      overview: "\(title) overview",
                      airDate: String(format: "%04ld-06-%02ld", 2001 + Int(seasonNumber), Int(episodeNumber)),
                      runtimeMinutes: 55 + Int(episodeNumber),
                      fileName: String(format: "The Wire S%02ldE%02ld.mkv", Int(seasonNumber), Int(episodeNumber)),
                      file: goldenFile(number, String(format: "The Wire S%02ldE%02ld.mkv", Int(seasonNumber), Int(episodeNumber))),
                      still: image(0xd00 + number, .still))
    }

    private var target: DetailEpisode {
        var value = episode(0x221, season: 0x211, 1, 1, "The Target")
        value.guestStars = [actor(3, "Guest Star", "Witness")]
        value.crew = [DetailCredit(id: "crew-credit-2", name: "Writer One", role: "Writer", department: "Writing", personID: 8_002)]
        return value
    }

    private var detail: DetailEpisode { episode(0x222, season: 0x211, 1, 2, "The Detail") }
    private var ebbTide: DetailEpisode { episode(0x223, season: 0x212, 2, 1, "Ebb Tide") }

    private var wireRecord: DetailRecord {
        .series(wireSeries, seasons: [seasonOne, seasonTwo], episodes: .available([target, detail, ebbTide]))
    }
}
