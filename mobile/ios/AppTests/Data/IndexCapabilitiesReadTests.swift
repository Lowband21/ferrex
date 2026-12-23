import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexClient

/// The index capabilities as library Browse reads them: client-core's
/// `decodeCatalogIndexCapabilities`, then what that offers one library's
/// Browse (`LibraryIndexCapabilities`) and the refusals `LiveLibraryIndex`
/// shows. The corpus's answers (`ClientCoreCorpus`, the bytes the server's
/// types render) and the tolerance cases, in bodies written in the handler's
/// shape, are pinned to what the Swift read Browse used before offered, a
/// port of Android's `LibraryIndexCapabilities`; both reads were compared on
/// each of them before the Swift read was deleted.
final class IndexCapabilitiesReadTests: XCTestCase {
    private typealias Corpus = ClientCoreCorpus

    private func decoded(_ answer: Corpus.Answer) throws -> CatalogIndexCapabilities {
        try decodeCatalogIndexCapabilities(status: UInt16(answer.status), retryAfter: answer.retryAfter, body: answer.body)
    }

    func testTheCorpusCapabilitiesProjectAsPinned() throws {
        let every: [CatalogSort] = [.title, .dateAdded, .createdAt, .releaseDate, .lastWatched, .rating, .runtime,
                                    .popularity, .bitrate, .fileSize, .contentRating, .resolution]
        let modes: [CatalogFilterMode] = [.mediaType, .genresAny, .yearRange, .ratingRange, .resolutionRange, .watchStatus,
                                          .titleOverviewSearch, .contentRatingsAny]
        XCTAssertEqual(try decoded(Corpus.catalogIndexCapabilitiesCurrent),
                       CatalogIndexCapabilities(libraryReads: true, allLibraryReads: true, sorts: every, filterModes: modes,
                                                maxMembers: 100_000))
        // A server from before library-scoped indices: the all-libraries read only.
        XCTAssertEqual(try decoded(Corpus.catalogIndexCapabilitiesAllLibrariesOnly),
                       CatalogIndexCapabilities(libraryReads: false, allLibraryReads: true, sorts: every, filterModes: modes,
                                                maxMembers: 100_000))
    }

    /// A library's Browse is offered every sort and filter of the current
    /// server, and nothing by a server that prepares only the all-libraries
    /// index, although client-core lists its sorts.
    func testBrowseIsOfferedOnlyWhatALibrarysIndexPrepares() throws {
        XCTAssertEqual(LibraryIndexCapabilities(try decoded(Corpus.catalogIndexCapabilitiesCurrent)),
                       LibraryIndexCapabilities(sorts: BrowseSortField.allCases, filters: BrowseFilterField.allCases))
        XCTAssertEqual(LibraryIndexCapabilities(try decoded(Corpus.catalogIndexCapabilitiesAllLibrariesOnly)),
                       LibraryIndexCapabilities(sorts: [], filters: []))
    }

    // MARK: Tolerance

    private static let sorts = ["title", "date_added", "created_at", "release_date", "last_watched", "rating", "runtime",
                                "popularity", "bitrate", "file_size", "content_rating", "resolution"]
    private static let modes = ["media_type", "genres_any", "year_range", "rating_range", "resolution_range", "watch_status",
                                "title_overview_search", "content_ratings_any"]

    /// A capabilities answer in the handler's shape (`catalog::capabilities()`),
    /// with the lists and limit as sent.
    private func answer(sorts: [String] = IndexCapabilitiesReadTests.sorts, modes: [String] = IndexCapabilitiesReadTests.modes,
                        maxMembers: Int = 100_000) -> Data {
        let quoted = { (list: [String]) in list.map { "\"\($0)\"" }.joined(separator: ",") }
        return Data((#"{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"card_summaries_v1":true,"#
            + #""library_scoped_indices_v1":true,"home_row_windows_v1":true,"supported_sorts":[\#(quoted(sorts))],"#
            + #""supported_filter_modes":[\#(quoted(modes))],"max_members":\#(maxMembers)}}"#).utf8)
    }

    /// `count` names no server sorts or filters by.
    private func unknown(_ count: Int) -> [String] { (0..<count).map { "zz_unknown_\($0)" } }

    /// What a read offers one library's Browse: the sorts and filter modes by
    /// wire name, the most keys an answer may carry, and whether the default
    /// query is sent.
    private struct Offer: Equatable, CustomStringConvertible {
        let sorts: [String]
        let modes: [String]
        let maxMembers: Int
        let sendsDefault: Bool

        var description: String { "sorts \(sorts), modes \(modes), max \(maxMembers), sends \(sendsDefault)" }
    }

    /// client-core's read as Browse takes it: what it offers a library, and
    /// whether client-core builds the default query's request.
    private func offer(_ body: Data) throws -> Offer {
        let offered = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: body)
        let browse = LibraryIndexCapabilities(offered)
        let everything = try XCTUnwrap(LibraryBrowseQuery().catalogIndexQuery)
        let request = try? CatalogIndexRequest(requestId: LibraryFixtures.id(0xbeef),
                                               scope: .library(libraryId: CorpusSession.movies, kind: .movie),
                                               query: everything, capabilities: offered, expected: nil)
        return Offer(sorts: browse.availableSortFields.map(\.rawValue), modes: browse.availableFilterFields.map(\.rawValue),
                     maxMembers: offered.libraryReads ? Int(offered.maxMembers) : 0, sendsDefault: request != nil)
    }

    /// The tolerance cases, in bodies written in the handler's shape, each
    /// offer as the Swift read gave it. An unknown sort or filter mode is
    /// dropped, never a failure, and so is `watch_progress`, which the index
    /// does not prepare; each list counts as sent, unknown entries included,
    /// against its limit of 32; a `max_members` of 0 offers nothing, and one
    /// above 100,000 reads at most 100,000.
    func testTheToleranceCasesOfferWhatTheSwiftReadOffered() throws {
        let every = Offer(sorts: Self.sorts, modes: Self.modes, maxMembers: 100_000, sendsDefault: true)
        let nothing = Offer(sorts: [], modes: [], maxMembers: 0, sendsDefault: false)
        let cases: [(String, Data, Offer)] = [
            ("an unknown sort and filter mode",
             answer(sorts: ["rating", "zz_new_sort", "title"], modes: ["genres_any", "zz_new_mode", "media_type"]),
             Offer(sorts: ["title", "rating"], modes: ["media_type", "genres_any"], maxMembers: 100_000, sendsDefault: true)),
            ("watch_progress", answer(sorts: ["watch_progress"] + Self.sorts), every),
            ("only sorts this client does not offer", answer(sorts: ["watch_progress", "zz_new_sort"]),
             Offer(sorts: [], modes: Self.modes, maxMembers: 100_000, sendsDefault: false)),
            ("32 sorts as sent", answer(sorts: Self.sorts + unknown(20)), every),
            ("33 sorts as sent", answer(sorts: Self.sorts + unknown(21)), nothing),
            ("32 filter modes as sent", answer(modes: Self.modes + unknown(32 - Self.modes.count)), every),
            ("33 filter modes as sent", answer(modes: Self.modes + unknown(33 - Self.modes.count)), nothing),
            ("max_members 0", answer(maxMembers: 0), nothing),
            ("max_members 1", answer(maxMembers: 1),
             Offer(sorts: Self.sorts, modes: Self.modes, maxMembers: 1, sendsDefault: true)),
            ("max_members 100001", answer(maxMembers: 100_001), every),
        ]
        for (label, body, pinned) in cases {
            XCTAssertEqual(try offer(body), pinned, label)
        }
        // Above 100,000 a library's index is still offered, the all-libraries read is not.
        let current = try decoded(Corpus.catalogIndexCapabilitiesCurrent)
        let above = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: answer(maxMembers: 100_001))
        XCTAssertEqual(above, CatalogIndexCapabilities(libraryReads: true, allLibraryReads: false, sorts: current.sorts,
                                                       filterModes: current.filterModes, maxMembers: 100_000))
    }

    // MARK: Refusals

    /// What Browse shows instead of capabilities, or nil when they were read.
    private func refusal(_ status: UInt16, retryAfter: String? = nil, _ body: String = "") -> LibraryQueryOutcome? {
        switch IndexCapabilitiesRead(ClientCoreAnswer(status: status, retryAfter: retryAfter, body: Data(body.utf8))) {
        case .read: nil
        case .refused(let outcome): outcome
        }
    }

    /// Any 404 and a 501 mean the server has no index service, as Android's
    /// transport reads them; other refusals keep client-core's typed copy.
    /// A body without a field the server's type requires now fails the read,
    /// where the Swift read filled in an empty list and offered nothing; a
    /// sort that is not a string failed both.
    func testRefusalsReachBrowseTyped() {
        let unsupported = LibraryQueryOutcome.unsupported(LiveLibraryIndex.unsupportedServer)
        let unreadable = LibraryQueryOutcome.failure(ClientCoreReadFailure.response(.Malformed).message)
        XCTAssertEqual(refusal(404), unsupported)
        XCTAssertEqual(refusal(404, #"{"error":{"message":"not_found","status":404}}"#), unsupported)
        XCTAssertEqual(refusal(501), unsupported)
        XCTAssertEqual(refusal(503, retryAfter: " 30\t"), .failure("The server is busy. Retry in 30 seconds."))
        XCTAssertEqual(refusal(429, retryAfter: "Wed, 21 Oct 2015 07:28:00 GMT"), .failure("The server is busy. Retry shortly."))
        XCTAssertEqual(refusal(500), .failure("The server failed (HTTP 500). Retry."))
        XCTAssertEqual(refusal(200, #"{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"#
            + #""library_scoped_indices_v1":true,"supported_filter_modes":["media_type"],"max_members":10}}"#), unreadable,
                       "No supported_sorts")
        XCTAssertEqual(refusal(200, #"{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"#
            + #""library_scoped_indices_v1":true,"supported_sorts":["title",5],"supported_filter_modes":["media_type"],"#
            + #""max_members":10}}"#), unreadable, "A sort that is not a string")
        XCTAssertNil(refusal(200, String(decoding: answer(), as: UTF8.self)))
    }
}
