import XCTest
import FerrexPresentationCore
@testable import FerrexClient

/// The Libraries owner's state machine on the scripted catalog: binding,
/// library choice and fallback, draft and applied queries, stale answers,
/// server-side gating, failures, and per-library retention.
final class LibraryBrowseModelTests: XCTestCase {
    @MainActor
    private func loadedStore(_ catalog: BrowseFixtureCatalog? = nil) async -> BrowseStore {
        let store = BrowseStore(catalog: catalog ?? BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        await store.library.loadIfNeeded()
        return store
    }

    @MainActor
    func testUnboundStoreReadsNothing() async {
        let catalog = BrowseFixtureCatalog()
        let store = BrowseStore(catalog: catalog, images: BrowseFixtureImages())
        await store.library.loadIfNeeded()
        XCTAssertEqual(store.library.phase, .unbound)
        XCTAssertEqual(catalog.libraryReads, 0)
        XCTAssertEqual(catalog.queries, [])
        XCTAssertNil(store.anchor(for: .libraries))
    }

    @MainActor
    func testLoadSelectsEachKindAndRendersTheServerOrder() async throws {
        let catalog = BrowseFixtureCatalog()
        let store = await loadedStore(catalog)
        let model = store.library
        XCTAssertEqual(model.phase, .ready)
        XCTAssertEqual(model.tab, .movies)
        XCTAssertEqual(model.selectedLibrary, BrowseFixture.movies)
        XCTAssertEqual(model.selectedLibraryIDs[.series], BrowseFixture.shows.id)
        XCTAssertEqual(catalog.queries, [BrowseFixtureQuery(query: LibraryBrowseQuery(), library: BrowseFixture.movies.id)])
        let page = try XCTUnwrap(model.currentPage)
        XCTAssertEqual(page.cards.map(\.title), ["Zodiac", "Alien", "Memento", "Heat"], "Browse never reorders the server's answer")
        XCTAssertEqual(model.countLabel, "4 titles")
        XCTAssertEqual(model.appliedSummary, "4 of 4 · Title · A–Z ↑")
        XCTAssertEqual(model.controls.capabilities, BrowseFixture.everything)

        await model.loadIfNeeded()
        XCTAssertEqual(catalog.libraryReads, 1, "A binding reads its libraries once")
    }

    @MainActor
    func testApplySendsTheDraftAndAdmitsTheAnswer() async throws {
        let catalog = BrowseFixtureCatalog()
        catalog.answer = { query, _ in
            .success(LibraryQueryPage(query: query, counts: LibraryIndexCounts(total: 4, matched: 1),
                                      cards: [BrowseFixture.movieCards[3]]))
        }
        let store = await loadedStore(catalog)
        let model = store.library
        model.selectSortField(.rating)
        model.toggleGenre(.crime)
        model.editInput(.yearMin, "1990")
        model.editInput(.yearMax, "1999")
        XCTAssertTrue(model.controls.canApply)
        XCTAssertEqual(model.controls.applied, LibraryBrowseQuery(), "Edits stay a draft until Apply")

        await model.apply()
        let expected = LibraryBrowseQuery(sort: .rating, direction: .descending, genres: ["crime"],
                                          yearRange: BrowseScalarRange(min: 1990, max: 1999))
        XCTAssertEqual(catalog.queries.last, BrowseFixtureQuery(query: expected, library: BrowseFixture.movies.id))
        XCTAssertEqual(model.controls.applied, expected)
        XCTAssertFalse(model.controls.draftDiffers)
        XCTAssertEqual(model.currentPage?.cards.map(\.title), ["Heat"])
        XCTAssertEqual(model.countLabel, "1 of 4")
        XCTAssertEqual(model.appliedSummary, "1 of 4 · Rating · Highest rated first ↓ · 2 filters")
    }

    @MainActor
    func testIncompleteDraftBlocksApplyAndSendsNothing() async {
        let catalog = BrowseFixtureCatalog()
        let store = await loadedStore(catalog)
        let model = store.library
        model.editInput(.ratingMin, "7")
        XCTAssertEqual(model.controls.draftError, "Enter both bounds, or clear both for Any")
        XCTAssertFalse(model.controls.canApply)
        XCTAssertEqual(model.controls.draft, LibraryBrowseQuery(), "Incomplete text never becomes the draft query")
        await model.apply()
        XCTAssertEqual(catalog.queries.count, 1)

        model.toggleGenre(.drama)
        XCTAssertEqual(model.controls.inputs.ratingMin, "7", "A genre edit keeps the partly typed rating")
        XCTAssertFalse(model.controls.canApply)
        model.editInput(.ratingMax, "9.5")
        XCTAssertNil(model.controls.draftError)
        XCTAssertEqual(model.controls.draft.ratingRange, BrowseScalarRange(min: 70, max: 95))
        XCTAssertEqual(model.controls.draft.genres, ["drama"])
        XCTAssertTrue(model.controls.canApply)
    }

    @MainActor
    func testAnAnswerForAnOlderRequestIsDropped() async throws {
        let catalog = BrowseFixtureCatalog()
        let store = await loadedStore(catalog)
        let model = store.library
        catalog.answer = { query, _ in
            let title = query.genres.contains("crime") ? "Crime answer" : "Drama answer"
            return .success(LibraryQueryPage(query: query, counts: LibraryIndexCounts(total: 4, matched: 1),
                                             cards: [BrowseFixture.card(40, in: BrowseFixture.movies, title: title)]))
        }
        model.toggleGenre(.crime)
        catalog.holdNextQuery = true
        let older = Task { await model.apply() }
        let held = await BrowseFixture.settle { catalog.heldCount == 1 }
        XCTAssertTrue(held)
        XCTAssertTrue(model.controls.loading)
        XCTAssertNil(model.currentPage)
        XCTAssertEqual(model.countLabel, "Updating…")

        model.toggleGenre(.crime)
        model.toggleGenre(.drama)
        await model.apply()
        XCTAssertEqual(model.currentPage?.cards.map(\.title), ["Drama answer"])

        catalog.releaseHeld()
        await older.value
        XCTAssertEqual(model.currentPage?.cards.map(\.title), ["Drama answer"], "The older answer is dropped")
        XCTAssertEqual(model.controls.applied.genres, ["drama"])
        XCTAssertEqual(catalog.queries.count, 3)
    }

    @MainActor
    func testCancelAbandonsAnApplyInFlightAndReadsTheAppliedOrderAgain() async throws {
        let catalog = BrowseFixtureCatalog()
        let store = await loadedStore(catalog)
        let model = store.library
        model.toggleGenre(.horror)
        catalog.holdNextQuery = true
        let applying = Task { await model.apply() }
        let held = await BrowseFixture.settle { catalog.heldCount == 1 }
        XCTAssertTrue(held)

        await model.cancelDraft()
        XCTAssertEqual(model.controls.draft, LibraryBrowseQuery())
        XCTAssertEqual(model.controls.applied, LibraryBrowseQuery())
        XCTAssertEqual(catalog.queries.last?.query, LibraryBrowseQuery(), "The applied order is read once more")
        XCTAssertEqual(model.currentPage?.cards.count, 4)

        catalog.releaseHeld()
        await applying.value
        XCTAssertEqual(model.controls.applied, LibraryBrowseQuery(), "The abandoned apply never lands")
        XCTAssertNil(model.controls.error)

        model.toggleGenre(.horror)
        await model.cancelDraft()
        XCTAssertEqual(catalog.queries.count, 3, "With an admitted order, Cancel reads nothing")
    }

    @MainActor
    func testUnadvertisedControlsAreDisabledWithTheReason() async {
        let catalog = BrowseFixtureCatalog()
        catalog.capabilities = nil
        let store = await loadedStore(catalog)
        let controls = store.library.controls
        XCTAssertEqual(controls.allowedSortFields, [])
        XCTAssertEqual(controls.unavailableReason(BrowseSortField.rating), "Browse capabilities are not yet verified")
        XCTAssertEqual(controls.unavailableReason(BrowseFilterField.year), "Browse capabilities are not yet verified")

        catalog.capabilities = LibraryIndexCapabilities(sorts: [.title, .runtime], filters: [.mediaType])
        await store.library.selectLibrary(BrowseFixture.shows)
        let series = store.library.controls
        XCTAssertEqual(series.allowedSortFields, [.title], "Series have no runtime order")
        XCTAssertNil(series.unavailableReason(BrowseSortField.runtime), "Runtime is not offered for series at all")
        XCTAssertEqual(series.unavailableReason(BrowseSortField.rating), "This server does not advertise this sort")
        XCTAssertEqual(series.unavailableReason(BrowseFilterField.genres), "This server does not advertise this filter")
        store.library.toggleGenre(.drama)
        XCTAssertFalse(store.library.controls.canApply, "The server cannot answer a genre filter")
        store.library.stageSort(.rating, .descending)
        XCTAssertEqual(store.library.controls.draft.sort, .title, "An unadvertised sort is never staged")
    }

    @MainActor
    func testFailuresShowCopyUntilARetryIsAdmitted() async {
        let catalog = BrowseFixtureCatalog()
        catalog.answer = { _, _ in .preparing(retryAfterSeconds: 5) }
        let store = await loadedStore(catalog)
        let model = store.library
        XCTAssertEqual(model.controls.error, "Ferrex is preparing this library. Retry the selected library.")
        XCTAssertNil(model.currentPage)
        XCTAssertEqual(model.countLabel, "Unavailable")
        XCTAssertEqual(model.appliedSummary, "Browse unavailable")

        catalog.answer = { _, _ in .success(LibraryQueryPage(query: LibraryBrowseQuery(search: "other"),
                                                                 counts: LibraryIndexCounts(total: 1, matched: 1), cards: [])) }
        await model.retryQuery()
        XCTAssertEqual(model.controls.error, "Browse request was superseded", "An answer for another query is refused")

        let duplicated = BrowseFixture.movieCards[0]
        catalog.answer = { query, _ in .success(LibraryQueryPage(query: query, counts: LibraryIndexCounts(total: 2, matched: 2),
                                                                 cards: [duplicated, duplicated])) }
        await model.retryQuery()
        XCTAssertEqual(model.controls.error, "Browse returned duplicate items. Retry the selected library.")

        catalog.answer = nil
        await model.retryQuery()
        XCTAssertNil(model.controls.error)
        XCTAssertEqual(model.currentPage?.cards.count, 4)

        await model.retrySync()
        XCTAssertEqual(catalog.syncRetries, 1)
        XCTAssertEqual(catalog.libraryReads, 2, "Retry sync reads the libraries again")
    }

    /// What an outage left unread is read when the server is back, without a
    /// tap. A page that loaded stays as it is.
    @MainActor
    func testTheServersReturnReadsWhatTheOutageLeftUnread() async {
        let catalog = BrowseFixtureCatalog()
        let listed = catalog.snapshot
        catalog.snapshot = LibraryCatalogSnapshot(libraries: [], status: LibraryCacheStatus(freshness: .empty),
                                                  error: "The server did not answer")
        let store = await loadedStore(catalog)
        let model = store.library
        XCTAssertEqual(model.phase, .failed("The server did not answer"))
        catalog.snapshot = listed
        await model.restored()
        XCTAssertEqual(model.phase, .ready)
        XCTAssertEqual(catalog.syncRetries, 1)
        XCTAssertEqual(model.currentPage?.cards.count, 4)

        catalog.answer = { _, _ in .failure("The server did not answer") }
        await model.retryQuery()
        XCTAssertEqual(model.controls.error, "The server did not answer")
        catalog.answer = nil
        await model.restored()
        XCTAssertNil(model.controls.error)
        XCTAssertEqual(model.currentPage?.cards.count, 4)

        let asked = catalog.queries.count
        await model.restored()
        XCTAssertEqual(catalog.queries.count, asked)
        XCTAssertEqual(catalog.libraryReads, 2)
    }

    @MainActor
    func testARemovedLibraryFallsBackToAPermittedOne() async {
        let catalog = BrowseFixtureCatalog()
        let store = await loadedStore(catalog)
        await store.library.selectLibrary(BrowseFixture.films)
        XCTAssertEqual(store.library.selectedLibrary, BrowseFixture.films)

        catalog.snapshot = LibraryCatalogSnapshot(libraries: [BrowseFixture.shows, BrowseFixture.movies],
                                                  status: LibraryCacheStatus(freshness: .fresh))
        await store.library.load()
        XCTAssertEqual(store.library.selectedLibrary, BrowseFixture.movies)

        catalog.snapshot = LibraryCatalogSnapshot(libraries: [BrowseFixture.shows], status: LibraryCacheStatus(freshness: .fresh))
        await store.library.load()
        XCTAssertEqual(store.library.tab, .series, "With no movie library left, the series library shows")
        XCTAssertEqual(store.library.selectedLibrary, BrowseFixture.shows)

        catalog.snapshot = LibraryCatalogSnapshot(libraries: [], status: LibraryCacheStatus(freshness: .empty),
                                                  error: "Library list unavailable")
        await store.library.load()
        XCTAssertEqual(store.library.phase, .failed("Library list unavailable"))
    }

    @MainActor
    func testEachLibraryKeepsItsSelectionAndLayout() async {
        let store = await loadedStore()
        let model = store.library
        model.toggleGenre(.crime)
        await model.apply()
        model.setLayout(.wide)
        await model.selectLibrary(BrowseFixture.films)
        XCTAssertEqual(model.controls.applied, LibraryBrowseQuery())
        XCTAssertEqual(model.layout, .wide, "A library without its own layout takes the last chosen one")
        model.setLayout(.posters)

        await model.selectLibrary(BrowseFixture.movies)
        XCTAssertEqual(model.controls.applied.genres, ["crime"])
        XCTAssertEqual(model.layout, .wide)
        await model.selectLibrary(BrowseFixture.films)
        XCTAssertEqual(model.layout, .posters)
    }

    @MainActor
    func testAnotherAccountStartsOverAndANewEpochKeepsSelections() async throws {
        let catalog = BrowseFixtureCatalog()
        let store = await loadedStore(catalog)
        store.library.toggleGenre(.crime)
        await store.library.apply()
        let key = try XCTUnwrap(store.library.viewportKey)
        store.viewports.record(BrowseViewport(item: BrowseFixture.movieCards[1].key, index: 1), for: key)

        store.bind(BrowseFixture.authority(epoch: 2))
        XCTAssertNil(store.library.selectedLibrary)
        await store.library.loadIfNeeded()
        XCTAssertEqual(store.library.controls.applied.genres, ["crime"], "A new epoch of the same account keeps selections")
        XCTAssertNotNil(store.viewports.viewport(for: key))

        // An outage or reconnect (not ready, then the same account again) keeps everything.
        store.bind(nil)
        XCTAssertFalse(store.library.libraries.isEmpty)
        XCTAssertNotNil(store.viewports.viewport(for: key))
        store.bind(BrowseFixture.authority(epoch: 3))
        await store.library.loadIfNeeded()
        XCTAssertEqual(store.library.controls.applied.genres, ["crime"], "A not-ready trip keeps selections")
        XCTAssertNotNil(store.viewports.viewport(for: key), "A not-ready trip keeps viewports")

        store.bind(BrowseFixture.authority(account: "account-b"))
        XCTAssertEqual(store.library.phase, .loading)
        XCTAssertEqual(store.library.libraries, [])
        XCTAssertNil(store.viewports.viewport(for: key), "Another account never sees these viewports")
        await store.library.loadIfNeeded()
        XCTAssertEqual(store.library.controls.applied, LibraryBrowseQuery())

        store.signOut()
        XCTAssertEqual(store.library.phase, .unbound)
        XCTAssertEqual(store.library.libraries, [])
    }

    @MainActor
    func testATappedCardResolvesItsRouteAgainstTheAdmittedOrder() async throws {
        let store = await loadedStore()
        let model = store.library
        let heat = BrowseFixture.movieCards[3]
        let route = try XCTUnwrap(model.route(forCard: heat.key))
        XCTAssertEqual(route.item, ItemKey(kind: .movie, media: BrowseFixture.id(4).value, series: nil,
                                           library: BrowseFixture.movies.id.value))
        XCTAssertNil(model.route(forCard: BrowseFixture.movieCards[2].key), "A card without a library route does not open")
        XCTAssertNil(model.route(forCard: BrowseFixture.filmCards[0].key), "A card from another order does not open")
    }
}
