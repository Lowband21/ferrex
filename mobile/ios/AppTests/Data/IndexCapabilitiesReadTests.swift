import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexClient

/// The index capabilities in ferrex-client-core's corpus (`ClientCoreCorpus`,
/// the bytes the server's types render), read by client-core's export and by
/// the Swift read library Browse uses today (`IndexCapabilitiesWire`, a port
/// of Android's `LibraryIndexCapabilities`). Both must offer a library's
/// Browse the same sorts and filters.
final class IndexCapabilitiesReadTests: XCTestCase {
    private typealias Corpus = ClientCoreCorpus

    private func decoded(_ answer: Corpus.Answer) throws -> CatalogIndexCapabilities {
        try decodeCatalogIndexCapabilities(status: UInt16(answer.status), retryAfter: answer.retryAfter, body: answer.body)
    }

    /// The Swift read's capabilities, or nil when it refused the answer.
    private func swiftRead(_ answer: Corpus.Answer) -> LibraryIndexCapabilities? {
        let read = IndexCapabilitiesWire.decode(ClientCoreAnswer(status: UInt16(answer.status), retryAfter: answer.retryAfter,
                                                                 body: answer.body))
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
}
