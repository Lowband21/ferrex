import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Browse's viewports share the envelope's 32-entry recency order with the
/// other slices' instead of pushing them out.
final class BrowseSharedViewportTests: XCTestCase {
    @MainActor
    func testBrowseViewportsNeverEvictANewerAnchorFromAnotherSlice() async throws {
        let fixture = try XCTUnwrap(PresentationCorpus.fixtures("navigation").first { $0.name == "envelope_round_trip.json" })
        let stored: ShellEnvelope = try decode(field(fixture.json, "envelope"))
        let browse = (0..<32).map { ShellViewport(key: "home-row:row-\($0)", itemId: "card-\($0)", index: UInt32($0), offset: 0) }
        let collection = ShellViewport(key: "collection:abc:Wide", itemId: "member-1", index: 4, offset: 9)
        let shared = ShellEnvelope(
            identity: stored.identity, tab: stored.tab, movieLibraryId: nil, seriesLibraryId: nil, frameRoutes: [],
            browseLayout: .posters, collectionLayout: .wide, libraries: [], viewports: browse + [collection],
            layoutVisits: [], searchQuery: "", searchResultTab: "Movies")
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        store.adopt(shared)

        let updated = store.envelope(updating: shared)
        XCTAssertEqual(updated.viewports.count, 32)
        XCTAssertEqual(updated.viewports.last, collection, "The newer collection anchor stays")
        XCTAssertFalse(updated.viewports.contains { $0.key == "home-row:row-0" }, "The oldest entry goes")

        store.viewports.record(BrowseViewport(item: "card-5", index: 7), for: "home-row:row-5")
        let refreshed = store.envelope(updating: updated)
        XCTAssertEqual(refreshed.viewports.last?.key, "home-row:row-5", "A Browse viewport recorded again is the newest")
        XCTAssertTrue(refreshed.viewports.contains(collection))
        XCTAssertFalse(refreshed.viewports.contains { $0.key == "home-row:row-0" }, "A dropped entry stays out")
    }
}
