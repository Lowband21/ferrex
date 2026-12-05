import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Scroll-position and restore identity (LIB-05, LIB-08): viewports are kept
/// per library, query and layout, a layout switch carries the item and not the
/// offset, and Browse's fields survive the shared shell envelope's bytes.
final class BrowseRestoreTests: XCTestCase {
    func testAViewportTargetsTheSameItemThenItsIndex() {
        let keys = ["a", "b", "c"]
        XCTAssertEqual(BrowseViewport(item: "b", index: 0).target(in: keys), "b")
        XCTAssertEqual(BrowseViewport(item: "gone", index: 1).target(in: keys), "b")
        XCTAssertEqual(BrowseViewport(item: "gone", index: 9).target(in: keys), "c")
        XCTAssertEqual(BrowseViewport(item: nil, index: 0).target(in: keys), "a")
        XCTAssertNil(BrowseViewport(item: "a", index: 0).target(in: []))
        let viewport = BrowseViewport(item: "b", index: 4, offset: 12)
        XCTAssertEqual(viewport.anchor, ViewportAnchor(item: "b", index: 4, offset: 12))
        XCTAssertEqual(BrowseViewport(viewport.anchor), viewport)
        XCTAssertNil(BrowseViewport(item: String(repeating: "k", count: 1025), index: 0).anchor.item,
                     "Navigation drops an anchor item longer than it keeps")
    }

    @MainActor
    func testRetentionKeepsTheNewestThirtyTwoSurfaces() {
        let retention = BrowseViewportRetention()
        for index in 0..<40 {
            retention.record(BrowseViewport(item: "item-\(index)", index: index), for: "surface-\(index)")
        }
        XCTAssertNil(retention.viewport(for: "surface-7"))
        XCTAssertEqual(retention.viewport(for: "surface-8")?.item, "item-8")
        XCTAssertEqual(retention.shellViewports.count, 32)
        XCTAssertEqual(retention.shellViewports.last?.key, "surface-39")
        retention.record(BrowseViewport(item: "again", index: 0), for: "surface-8")
        XCTAssertEqual(retention.shellViewports.last?.key, "surface-8", "Recording refreshes recency")
        retention.record(BrowseViewport(item: "x", index: 0), for: String(repeating: "k", count: 8193))
        XCTAssertEqual(retention.shellViewports.count, 32, "An oversized key is refused")
        XCTAssertEqual(retention.viewport(for: "surface-9"), BrowseViewport(item: "item-9", index: 9))
    }

    @MainActor
    func testALayoutSwitchCarriesTheItemNotTheOffset() async throws {
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        await store.library.loadIfNeeded()
        let posters = try XCTUnwrap(store.library.viewportKey)
        let memento = BrowseFixture.movieCards[2].key
        store.viewports.record(BrowseViewport(item: memento, index: 2, offset: 40), for: posters)

        store.library.setLayout(.wide)
        let wide = try XCTUnwrap(store.library.viewportKey)
        XCTAssertNotEqual(posters, wide)
        XCTAssertEqual(store.viewports.viewport(for: wide), BrowseViewport(item: memento, index: 2, offset: 0))

        store.viewports.record(BrowseViewport(item: BrowseFixture.movieCards[3].key, index: 3, offset: 8), for: wide)
        store.library.setLayout(.posters)
        XCTAssertEqual(store.viewports.viewport(for: posters)?.offset, 40, "A visited layout keeps its own viewport")
        XCTAssertEqual(store.anchor(for: .libraries), ViewportAnchor(item: memento, index: 2, offset: 40))
        XCTAssertNil(store.anchor(for: .home))

        store.library.toggleGenre(.crime)
        await store.library.apply()
        XCTAssertNotEqual(store.library.viewportKey, posters, "Another applied query is another surface")
        XCTAssertNil(store.anchor(for: .libraries))
    }

    @MainActor
    func testTheShellEnvelopeRestoresSelectionsLayoutAndViewportsAcrossRelaunch() async throws {
        let fixture = try XCTUnwrap(PresentationCorpus.fixtures("navigation").first { $0.name == "envelope_round_trip.json" })
        let stored: ShellEnvelope = try decode(field(fixture.json, "envelope"))

        let before = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        before.bind(BrowseFixture.authority())
        await before.library.loadIfNeeded()
        before.library.toggleGenre(.crime)
        before.library.editInput(.yearMin, "1990")
        before.library.editInput(.yearMax, "1999")
        await before.library.apply()
        before.library.setLayout(.wide)
        await before.library.selectLibrary(BrowseFixture.shows)
        await before.library.selectLibrary(BrowseFixture.movies)
        let key = try XCTUnwrap(before.library.viewportKey)
        let viewport = BrowseViewport(item: BrowseFixture.movieCards[3].key, index: 3, offset: 21)
        before.viewports.record(viewport, for: key)

        let updated = before.envelope(updating: stored)
        XCTAssertEqual(updated.identity, stored.identity, "Browse never rewrites the envelope's owner")
        XCTAssertEqual(updated.frameRoutes, stored.frameRoutes)
        XCTAssertEqual(updated.layoutVisits, stored.layoutVisits)
        XCTAssertEqual(updated.searchQuery, stored.searchQuery)
        XCTAssertEqual(updated.tab, .movies)
        XCTAssertEqual(updated.browseLayout, .wide)
        let bytes = try XCTUnwrap(shellEnvelopeEncode(envelope: updated))
        let decoded = try XCTUnwrap(shellEnvelopeDecode(bytes: bytes))
        XCTAssertEqual(decoded, updated, "Browse's fields are within every envelope bound")

        let catalog = BrowseFixtureCatalog()
        let after = BrowseStore(catalog: catalog, images: BrowseFixtureImages())
        after.bind(BrowseFixture.authority())
        after.adopt(decoded)
        await after.library.loadIfNeeded()
        XCTAssertEqual(after.library.selectedLibrary, BrowseFixture.movies)
        XCTAssertEqual(after.library.selectedLibraryIDs[.series], BrowseFixture.shows.id)
        XCTAssertEqual(after.library.controls.applied, before.library.controls.applied)
        XCTAssertEqual(catalog.queries.first?.query, before.library.controls.applied, "The restored query is what the server is asked")
        XCTAssertEqual(after.library.layout, .wide)
        XCTAssertEqual(after.library.viewportKey, key)
        XCTAssertEqual(after.viewports.viewport(for: key), viewport)
        XCTAssertEqual(after.anchor(for: .libraries)?.item, BrowseFixture.movieCards[3].key)
    }

    @MainActor
    func testAnEnvelopeAdoptedAfterTheFirstLoadReplacesWhatIsOnScreen() async throws {
        let fixture = try XCTUnwrap(PresentationCorpus.fixtures("navigation").first { $0.name == "envelope_round_trip.json" })
        let stored: ShellEnvelope = try decode(field(fixture.json, "envelope"))
        let source = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        source.bind(BrowseFixture.authority())
        await source.library.loadIfNeeded()
        await source.library.selectLibrary(BrowseFixture.films)
        source.library.toggleGenre(.drama)
        await source.library.apply()
        let saved = source.envelope(updating: stored)

        let catalog = BrowseFixtureCatalog()
        let store = BrowseStore(catalog: catalog, images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        await store.library.loadIfNeeded()
        store.library.toggleGenre(.crime)
        await store.library.apply()
        let revision = store.bindingRevision
        store.adopt(saved)
        XCTAssertGreaterThan(store.bindingRevision, revision, "The destination reads again")
        XCTAssertNil(store.library.selectedLibrary)
        await store.library.loadIfNeeded()
        XCTAssertEqual(store.library.selectedLibrary, BrowseFixture.films)
        XCTAssertEqual(store.library.controls.applied.genres, ["drama"])
        XCTAssertEqual(catalog.queries.last, BrowseFixtureQuery(query: source.library.controls.applied,
                                                                library: BrowseFixture.films.id))
    }

    @MainActor
    func testAnotherSlicesViewportsPassThroughTheEnvelope() async throws {
        let fixture = try XCTUnwrap(PresentationCorpus.fixtures("navigation").first { $0.name == "envelope_round_trip.json" })
        let stored: ShellEnvelope = try decode(field(fixture.json, "envelope"))
        let collection = ShellViewport(key: "collection:abc:Wide", itemId: "member-1", index: 4, offset: 9)
        let shared = ShellEnvelope(
            identity: stored.identity, tab: stored.tab, movieLibraryId: nil, seriesLibraryId: nil, frameRoutes: [],
            browseLayout: .posters, collectionLayout: .wide, libraries: [],
            viewports: [collection, ShellViewport(key: "library:Movies:stale:Posters:query:x", itemId: nil, index: 0, offset: 0)],
            layoutVisits: [], searchQuery: "", searchResultTab: "Movies")
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        store.adopt(shared)
        XCTAssertNil(store.viewports.viewport(for: collection.key), "Browse adopts only its own viewports")
        await store.library.loadIfNeeded()
        let key = try XCTUnwrap(store.library.viewportKey)
        store.viewports.record(BrowseViewport(item: BrowseFixture.movieCards[1].key, index: 1), for: key)
        let updated = store.envelope(updating: shared)
        XCTAssertEqual(updated.viewports.map(\.key), [collection.key, "library:Movies:stale:Posters:query:x", key])
        XCTAssertEqual(updated.viewports.first, collection, "Another slice's viewport passes through unchanged")
        XCTAssertTrue(BrowseViewportRetention.owns("search:abc"))
        XCTAssertFalse(BrowseViewportRetention.owns("collection:abc:Wide"))
    }

    @MainActor
    func testAStoredSelectionThatDoesNotDecodeIsDropped() async throws {
        let fixture = try XCTUnwrap(PresentationCorpus.fixtures("navigation").first { $0.name == "envelope_round_trip.json" })
        let stored: ShellEnvelope = try decode(field(fixture.json, "envelope"))
        let broken = ShellEnvelope(
            identity: stored.identity, tab: .movies, movieLibraryId: BrowseFixture.movies.id.value.uppercased(),
            seriesLibraryId: "not-a-library", frameRoutes: [], browseLayout: .posters, collectionLayout: .wide,
            libraries: [ShellLibraryView(libraryId: BrowseFixture.movies.id.value, tab: .movies, sort: "rating.descending",
                                         filter: "query", layout: .wide, browse: "{")],
            viewports: [], layoutVisits: [], searchQuery: "", searchResultTab: "Movies")
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        store.adopt(broken)
        await store.library.loadIfNeeded()
        XCTAssertEqual(store.library.selectedLibrary, BrowseFixture.movies, "An uppercase id is admitted in canonical form")
        XCTAssertEqual(store.library.controls.applied, LibraryBrowseQuery(), "A selection that does not decode is never guessed")
        XCTAssertEqual(store.library.layout, .posters, "The dropped entry's layout is not adopted either")
        XCTAssertEqual(store.library.selectedLibraryIDs[.series], BrowseFixture.shows.id,
                       "An id that is not a UUID falls back to a permitted library")
    }
}
