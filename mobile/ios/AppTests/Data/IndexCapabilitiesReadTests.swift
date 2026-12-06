import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexClient

/// The index capabilities in ferrex-client-core's corpus (`ClientCoreCorpus`,
/// the bytes the server's types render) and the tolerance cases in bodies
/// written in the handler's shape, read by client-core's export and by the
/// Swift read library Browse uses today (`IndexCapabilitiesWire`, a port of
/// Android's `LibraryIndexCapabilities`). Both must offer a library's Browse
/// the same sorts and filters.
final class IndexCapabilitiesReadTests: XCTestCase {
    private typealias Corpus = ClientCoreCorpus

    private func decoded(_ answer: Corpus.Answer) throws -> CatalogIndexCapabilities {
        try decodeCatalogIndexCapabilities(status: UInt16(answer.status), retryAfter: answer.retryAfter, body: answer.body)
    }

    /// The Swift read's capabilities, or nil when it refused the answer.
    private func swiftRead(_ answer: Corpus.Answer) -> LibraryIndexCapabilities? {
        swiftRead(status: UInt16(answer.status), retryAfter: answer.retryAfter, body: answer.body)
    }

    private func swiftRead(status: UInt16 = 200, retryAfter: String? = nil, body: Data) -> LibraryIndexCapabilities? {
        let read = IndexCapabilitiesWire.decode(ClientCoreAnswer(status: status, retryAfter: retryAfter, body: body))
        guard case .read(let capabilities) = read else { return nil }
        return capabilities
    }

    private func name(_ sort: CatalogSort) -> String {
        switch sort {
        case .title: "title"
        case .dateAdded: "date_added"
        case .createdAt: "created_at"
        case .releaseDate: "release_date"
        case .lastWatched: "last_watched"
        case .rating: "rating"
        case .runtime: "runtime"
        case .popularity: "popularity"
        case .bitrate: "bitrate"
        case .fileSize: "file_size"
        case .contentRating: "content_rating"
        case .resolution: "resolution"
        }
    }

    private func name(_ mode: CatalogFilterMode) -> String {
        switch mode {
        case .mediaType: "media_type"
        case .genresAny: "genres_any"
        case .yearRange: "year_range"
        case .ratingRange: "rating_range"
        case .resolutionRange: "resolution_range"
        case .watchStatus: "watch_status"
        case .titleOverviewSearch: "title_overview_search"
        }
    }

    func testTheCorpusCapabilitiesProjectAsPinned() throws {
        let every: [CatalogSort] = [.title, .dateAdded, .createdAt, .releaseDate, .lastWatched, .rating, .runtime,
                                    .popularity, .bitrate, .fileSize, .contentRating, .resolution]
        let modes: [CatalogFilterMode] = [.mediaType, .genresAny, .yearRange, .ratingRange, .resolutionRange, .watchStatus,
                                          .titleOverviewSearch]
        XCTAssertEqual(try decoded(Corpus.catalogIndexCapabilitiesCurrent),
                       CatalogIndexCapabilities(libraryReads: true, allLibraryReads: true, sorts: every, filterModes: modes,
                                                maxMembers: 100_000))
        // A server from before library-scoped indices: the all-libraries read only.
        XCTAssertEqual(try decoded(Corpus.catalogIndexCapabilitiesAllLibrariesOnly),
                       CatalogIndexCapabilities(libraryReads: false, allLibraryReads: true, sorts: every, filterModes: modes,
                                                maxMembers: 100_000))
    }

    func testClientCoreOffersBrowseWhatTheSwiftReadOffers() throws {
        for answer in [Corpus.catalogIndexCapabilitiesCurrent, Corpus.catalogIndexCapabilitiesAllLibrariesOnly] {
            let rust = try decoded(answer)
            let swift = try XCTUnwrap(swiftRead(answer), answer.path)
            XCTAssertEqual(rust.libraryReads ? rust.sorts.map { name($0) } : [], swift.availableSortFields.map(\.rawValue),
                           answer.path)
            XCTAssertEqual(rust.libraryReads ? rust.filterModes.map { name($0) } : [],
                           swift.availableFilterFields.map(\.rawValue), answer.path)
            if rust.libraryReads { XCTAssertEqual(Int(rust.maxMembers), min(swift.maxMembers, LiveLibraryIndex.maxMembers)) }
        }
    }

    // MARK: Tolerance

    private static let sorts = ["title", "date_added", "created_at", "release_date", "last_watched", "rating", "runtime",
                                "popularity", "bitrate", "file_size", "content_rating", "resolution"]
    private static let modes = ["media_type", "genres_any", "year_range", "rating_range", "resolution_range", "watch_status",
                                "title_overview_search"]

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

    /// client-core's read: offered only when it prepares a library's index,
    /// and the default query is sent when client-core builds its request.
    private func rustOffer(_ body: Data) throws -> Offer {
        let rust = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: body)
        let query = CatalogIndexQuery(sort: .title, order: .ascending, genres: [], yearRange: nil, ratingRange: nil,
                                      resolutionRange: nil, watchStatus: nil, search: nil)
        let request = try? CatalogIndexRequest(requestId: LibraryFixtures.id(0xbeef),
                                               scope: .library(libraryId: CorpusSession.movies, kind: .movie),
                                               query: query, capabilities: rust, expected: nil)
        guard rust.libraryReads else { return Offer(sorts: [], modes: [], maxMembers: 0, sendsDefault: request != nil) }
        return Offer(sorts: rust.sorts.map { name($0) }, modes: rust.filterModes.map { name($0) },
                     maxMembers: Int(rust.maxMembers), sendsDefault: request != nil)
    }

    /// The Swift read Browse uses today: what its capabilities offer, the
    /// maximum `LiveLibraryIndex` checks an answer against, and its gate.
    private func swiftOffer(_ body: Data) throws -> Offer {
        let swift = try XCTUnwrap(swiftRead(body: body))
        let sorts = swift.availableSortFields.map(\.rawValue), modes = swift.availableFilterFields.map(\.rawValue)
        let offered = !sorts.isEmpty || !modes.isEmpty
        return Offer(sorts: sorts, modes: modes, maxMembers: offered ? min(swift.maxMembers, LiveLibraryIndex.maxMembers) : 0,
                     sendsDefault: swift.supports(LibraryBrowseQuery()))
    }

    /// The tolerance cases, in bodies written in the handler's shape: both
    /// reads offer one library's Browse the same, and each offer is pinned.
    /// An unknown sort or filter mode is dropped, never a failure, and so is
    /// `watch_progress`, which the index does not prepare; each list counts
    /// as sent, unknown entries included, against its limit of 32; a
    /// `max_members` of 0 offers nothing, and one above 100,000 reads at
    /// most 100,000.
    func testClientCoreToleratesWhatTheSwiftReadTolerates() throws {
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
            ("32 filter modes as sent", answer(modes: Self.modes + unknown(25)), every),
            ("33 filter modes as sent", answer(modes: Self.modes + unknown(26)), nothing),
            ("max_members 0", answer(maxMembers: 0), nothing),
            ("max_members 1", answer(maxMembers: 1),
             Offer(sorts: Self.sorts, modes: Self.modes, maxMembers: 1, sendsDefault: true)),
            ("max_members 100001", answer(maxMembers: 100_001), every),
        ]
        for (label, body, pinned) in cases {
            let rust = try rustOffer(body)
            XCTAssertEqual(rust, try swiftOffer(body), label)
            XCTAssertEqual(rust, pinned, label)
        }
        // Above 100,000 a library's index is still offered, the all-libraries read is not.
        let current = try decoded(Corpus.catalogIndexCapabilitiesCurrent)
        let above = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: answer(maxMembers: 100_001))
        XCTAssertEqual(above, CatalogIndexCapabilities(libraryReads: true, allLibraryReads: false, sorts: current.sorts,
                                                       filterModes: current.filterModes, maxMembers: 100_000))
    }
}
