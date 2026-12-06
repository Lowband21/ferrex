import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexClient

/// client-core's index request and the check of its answer
/// (`CatalogIndexRequest`, `CatalogIndexHandle.decodeAnswer`), which library
/// Browse reads through (`LiveLibraryIndex`): Browse's query reaches the
/// request whole, as Android encodes it, and each index answer in
/// client-core's corpus answers the request client-core builds for it.
final class CatalogIndexRequestTests: XCTestCase {
    private typealias Corpus = ClientCoreCorpus

    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    private func offered() throws -> CatalogIndexCapabilities {
        try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: Corpus.catalogIndexCapabilitiesCurrent.body)
    }

    private func json(_ data: Data) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: data)
    }

    /// The request client-core builds for Browse's `query` in `library`.
    private func request(_ query: LibraryBrowseQuery, library: String, kind: CatalogMediaKind) throws -> CatalogIndexRequest {
        let asked = try XCTUnwrap(XCTUnwrap(query.canonical()).catalogIndexQuery)
        return try CatalogIndexRequest(requestId: id(0xbeef), scope: .library(libraryId: library, kind: kind), query: asked,
                                       capabilities: offered(), expected: nil)
    }

    /// Each filter, sort and direction Browse sets is sent as Android's
    /// `LibraryCatalogRequest.create` encodes it: explicit nulls, genres
    /// canonical in UTF-8 byte order, the search trimmed and dropped when
    /// blank, and the externally tagged watch status.
    func testBrowsesQueryReachesTheRequestWhole() throws {
        let cases: [(LibraryBrowseQuery, String)] = [
            (LibraryBrowseQuery(),
             #"{"media_type":"MEDIA","genres":[],"year_range":null,"rating_range":null,"resolution_range":null,"#
                + #""watch_status":null,"search":null,"sort":"title","order":"ascending"}"#),
            (LibraryBrowseQuery(sort: .rating, direction: .descending, genres: [" Science Fiction", "drama", "DRAMA"],
                                yearRange: BrowseScalarRange(min: 2010, max: 2020),
                                resolutionRange: BrowseScalarRange(min: 720, max: 2160),
                                watchStatus: .recentlyWatched(days: 30), search: " visitors "),
             #"{"media_type":"MEDIA","genres":["drama","science fiction"],"year_range":{"min":2010,"max":2020},"#
                + #""rating_range":null,"resolution_range":{"min":720,"max":2160},"#
                + #""watch_status":{"RecentlyWatched":{"days":30}},"search":"visitors","sort":"rating","order":"descending"}"#),
            (LibraryBrowseQuery(sort: .dateAdded, direction: .descending, ratingRange: BrowseScalarRange(min: 70, max: 100),
                                watchStatus: .inProgress, search: "  "),
             #"{"media_type":"MEDIA","genres":[],"year_range":null,"rating_range":{"min":70,"max":100},"#
                + #""resolution_range":null,"watch_status":"InProgress","search":null,"sort":"date_added","#
                + #""order":"descending"}"#),
        ]
        for (query, filters) in cases {
            for (library, kind, media) in [(CorpusSession.movies, CatalogMediaKind.movie, "movie"),
                                           (CorpusSession.shows, .series, "series")] {
                let sent = try request(query, library: library, kind: kind)
                let expected = #"{"schema_version":1,"request_id":"\#(id(0xbeef))","library_id":"\#(library)","#
                    + #""filters":\#(filters.replacingOccurrences(of: "MEDIA", with: media)),"expected":null}"#
                XCTAssertEqual(try json(sent.body()), try json(Data(expected.utf8)), "\(query) in \(media)")
                XCTAssertEqual(sent.path(), "/api/v1/libraries/indices/all")
                XCTAssertEqual(sent.requestId(), id(0xbeef))
            }
        }
    }

    /// Browse's bounds become the wire's integers exactly, never clamped:
    /// a value they cannot hold is no query.
    func testAValueTheWireCannotHoldIsNoQuery() {
        XCTAssertNotNil(LibraryBrowseQuery(resolutionRange: BrowseScalarRange(min: 0, max: 65_535)).catalogIndexQuery)
        XCTAssertNil(LibraryBrowseQuery(resolutionRange: BrowseScalarRange(min: 0, max: 65_536)).catalogIndexQuery)
        XCTAssertNil(LibraryBrowseQuery(yearRange: BrowseScalarRange(min: -1, max: 2000)).catalogIndexQuery)
        XCTAssertNil(LibraryBrowseQuery(watchStatus: .recentlyWatched(days: -1)).catalogIndexQuery)
    }

    func testEachCorpusAnswerAnswersTheRequestClientCoreBuilds() throws {
        let everything = try XCTUnwrap(LibraryBrowseQuery().catalogIndexQuery)
        let library = try CatalogIndexRequest(requestId: id(0xbef1), scope: .library(libraryId: CorpusSession.movies, kind: .movie),
                                              query: everything, capabilities: offered(), expected: nil)
        let movies = try CatalogIndexHandle.decodeAnswer(request: library, status: 200, retryAfter: nil,
                                                         body: Corpus.catalogIndexLibraryMovies.body)
        XCTAssertEqual(movies.summary().movies, CatalogIndexCount(total: 2, matched: 2))
        XCTAssertEqual(movies.window(offset: 0, limit: 256).items,
                       [CatalogIndexItem(mediaId: id(0x101), kind: .movie, libraryId: CorpusSession.movies),
                        CatalogIndexItem(mediaId: id(0x102), kind: .movie, libraryId: CorpusSession.movies)])

        let every = try CatalogIndexRequest(requestId: id(0xbeef),
                                            scope: .allLibraries(kind: nil, libraryIds: [CorpusSession.shows, CorpusSession.movies]),
                                            query: everything, capabilities: offered(), expected: nil)
        let all = try CatalogIndexHandle.decodeAnswer(request: every, status: 200, retryAfter: nil,
                                                      body: Corpus.catalogIndexAllLibraries.body)
        XCTAssertEqual(all.summary().total, 3)
        let nothing = try CatalogIndexRequest(requestId: id(0xbef0), scope: .allLibraries(kind: nil, libraryIds: []),
                                              query: everything, capabilities: offered(), expected: nil)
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
