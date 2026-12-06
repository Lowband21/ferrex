import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexClient

/// client-core's index request and the check of its answer
/// (`CatalogIndexRequest`, `CatalogIndexHandle.decodeAnswer`), next to the
/// Swift read library Browse uses today (`LiveLibraryIndex`, which builds its
/// own request and makes the caller's checks itself): client-core sends the
/// request the Swift read sends, and each index answer in client-core's
/// corpus answers the request client-core builds for it.
final class CatalogIndexRequestTests: XCTestCase {
    private typealias Corpus = ClientCoreCorpus

    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    private func offered() throws -> CatalogIndexCapabilities {
        try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: Corpus.catalogIndexCapabilitiesCurrent.body)
    }

    /// The Swift read's query as client-core takes it.
    private func query(_ query: LibraryBrowseQuery) -> CatalogIndexQuery {
        let sorts: [BrowseSortField: CatalogSort] = [
            .title: .title, .dateAdded: .dateAdded, .createdAt: .createdAt, .releaseDate: .releaseDate,
            .lastWatched: .lastWatched, .rating: .rating, .runtime: .runtime, .popularity: .popularity,
            .bitrate: .bitrate, .fileSize: .fileSize, .contentRating: .contentRating, .resolution: .resolution,
        ]
        func range(_ value: BrowseScalarRange?) -> CatalogRange? {
            value.map { CatalogRange(min: UInt16(clamping: $0.min), max: UInt16(clamping: $0.max)) }
        }
        var watch: CatalogWatchStatus?
        switch query.watchStatus {
        case nil: watch = nil
        case .unwatched: watch = .unwatched
        case .inProgress: watch = .inProgress
        case .completed: watch = .completed
        case .recentlyWatched(let days): watch = .recentlyWatched(days: UInt32(clamping: days))
        }
        return CatalogIndexQuery(sort: sorts[query.sort]!, order: query.direction == .ascending ? .ascending : .descending,
                                 genres: Array(query.genres), yearRange: range(query.yearRange),
                                 ratingRange: range(query.ratingRange), resolutionRange: range(query.resolutionRange),
                                 watchStatus: watch, search: query.search)
    }

    private func json(_ data: Data) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: data)
    }

    func testClientCoreSendsTheRequestTheSwiftReadSends() throws {
        let queries = [
            LibraryBrowseQuery(),
            LibraryBrowseQuery(sort: .rating, direction: .descending, genres: [" Science Fiction", "drama", "DRAMA"],
                               yearRange: BrowseScalarRange(min: 2010, max: 2020),
                               resolutionRange: BrowseScalarRange(min: 720, max: 2160),
                               watchStatus: .recentlyWatched(days: 30), search: " visitors "),
            LibraryBrowseQuery(sort: .dateAdded, direction: .descending, ratingRange: BrowseScalarRange(min: 70, max: 100),
                               watchStatus: .inProgress, search: "  "),
        ]
        for browse in queries {
            let canonical = try XCTUnwrap(browse.canonical())
            for (library, kind) in [(CorpusSession.movies, CatalogMediaKind.movie), (CorpusSession.shows, .series)] {
                let swift = IndexRequest(requestID: id(0xbeef), library: library, kind: kind, query: canonical)
                let rust = try CatalogIndexRequest(requestId: id(0xbeef), scope: .library(libraryId: library, kind: kind),
                                                   query: query(browse), capabilities: offered(), expected: nil)
                XCTAssertEqual(try json(rust.body()), try json(swift.body()), "\(browse)")
                XCTAssertEqual(rust.path(), "/" + LiveLibraryIndex.indexPath)
                XCTAssertEqual(rust.requestId(), id(0xbeef))
            }
        }
    }

    func testEachCorpusAnswerAnswersTheRequestClientCoreBuilds() throws {
        let library = try CatalogIndexRequest(requestId: id(0xbef1), scope: .library(libraryId: CorpusSession.movies, kind: .movie),
                                              query: query(LibraryBrowseQuery()), capabilities: offered(), expected: nil)
        let movies = try CatalogIndexHandle.decodeAnswer(request: library, status: 200, retryAfter: nil,
                                                         body: Corpus.catalogIndexLibraryMovies.body)
        XCTAssertEqual(movies.summary().movies, CatalogIndexCount(total: 2, matched: 2))
        XCTAssertEqual(movies.window(offset: 0, limit: 256).items,
                       [CatalogIndexItem(mediaId: id(0x101), kind: .movie, libraryId: CorpusSession.movies),
                        CatalogIndexItem(mediaId: id(0x102), kind: .movie, libraryId: CorpusSession.movies)])

        let every = try CatalogIndexRequest(requestId: id(0xbeef),
                                            scope: .allLibraries(kind: nil, libraryIds: [CorpusSession.shows, CorpusSession.movies]),
                                            query: query(LibraryBrowseQuery()), capabilities: offered(), expected: nil)
        let all = try CatalogIndexHandle.decodeAnswer(request: every, status: 200, retryAfter: nil,
                                                      body: Corpus.catalogIndexAllLibraries.body)
        XCTAssertEqual(all.summary().total, 3)
        let nothing = try CatalogIndexRequest(requestId: id(0xbef0), scope: .allLibraries(kind: nil, libraryIds: []),
                                              query: query(LibraryBrowseQuery()), capabilities: offered(), expected: nil)
        let none = try CatalogIndexHandle.decodeAnswer(request: nothing, status: 200, retryAfter: nil,
                                                       body: Corpus.catalogIndexNoReadableLibrary.body)
        XCTAssertEqual(none.summary().total, 0)

        // decode accepts the all-libraries answer whatever was asked; decodeAnswer refuses it for one library.
        XCTAssertNoThrow(try CatalogIndexHandle.decode(status: 200, retryAfter: nil, body: Corpus.catalogIndexAllLibraries.body))
        do {
            _ = try CatalogIndexHandle.decodeAnswer(request: library, status: 200, retryAfter: nil,
                                                    body: Corpus.catalogIndexAllLibraries.body)
            XCTFail("The all-libraries answer answered one library's request")
        } catch CatalogIndexAnswerError.Mismatch {}
    }
}
