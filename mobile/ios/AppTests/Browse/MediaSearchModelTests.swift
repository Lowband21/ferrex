import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Debounced lookup, independent collection drafts and stale response handling.
final class MediaSearchModelTests: XCTestCase {
    @MainActor
    private func boundModel(_ service: BrowseFixtureSearch) -> MediaSearchModel {
        let model = MediaSearchModel(service: service, debounce: { true })
        model.bind(BrowseFixture.authority())
        return model
    }

    @MainActor
    func testTwoCharactersSearchAfterTheDebounceAndOneAsksForMore() async {
        let service = BrowseFixtureSearch()
        service.answer = { request in BrowseFixture.page(request.text, [BrowseFixture.result(1, "Heat")]) }
        let unbound = MediaSearchModel(service: service, debounce: { true })
        XCTAssertEqual(unbound.state.phase, .unavailable)

        let model = boundModel(service)
        XCTAssertEqual(model.state.phase, .idle)
        model.editQuery("h")
        XCTAssertEqual(model.state.phase, .keepTyping)
        await model.runPendingSearch()
        XCTAssertEqual(service.requests, [])

        let revision = model.pendingRevision
        model.editQuery("he")
        XCTAssertGreaterThan(model.pendingRevision, revision)
        XCTAssertEqual(model.state.phase, .idle)
        await model.runPendingSearch()
        XCTAssertEqual(service.requests, [MediaSearchRequest(text: "he", tab: .movies, cursor: nil)])
        XCTAssertEqual(model.state.phase, .ready)
        XCTAssertEqual(model.state.entries.count, 1)

        let settled = model.pendingRevision
        model.editQuery(" he ")
        XCTAssertEqual(model.pendingRevision, settled, "Surrounding spaces never reset the results")
        XCTAssertEqual(model.state.entries.count, 1)
        XCTAssertEqual(model.state.query, " he ")

        let cancelled = MediaSearchModel(service: service, debounce: { false })
        cancelled.bind(BrowseFixture.authority())
        cancelled.editQuery("heat")
        await cancelled.runPendingSearch()
        XCTAssertEqual(service.requests.count, 1, "A debounce cut short by more typing sends nothing")
    }

    @MainActor
    func testResultsKeepTheServerOrderAndRefuseInvalidAnswers() async throws {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        service.answer = { request in
            BrowseFixture.page(request.text, [BrowseFixture.result(2, "Zodiac", section: .titles),
                                              BrowseFixture.result(1, "Alien", section: .people)])
        }
        model.editQuery("film")
        await model.runPendingSearch()
        XCTAssertEqual(model.state.entries.map(\.key).count, 2)
        let titles = model.state.entries.compactMap { entry -> String? in
            if case .resolved(let result) = entry.row { return result.title }
            return nil
        }
        XCTAssertEqual(titles, ["Zodiac", "Alien"], "Search never reorders the server's answer")

        service.answer = { request in
            BrowseFixture.page(request.text, [BrowseFixture.result(1, "Alien"), BrowseFixture.result(1, "Alien")])
        }
        await model.retry()
        XCTAssertEqual(model.state.canRetry, false, "Retry is only offered after a retryable failure")
        model.editQuery("films")
        await model.runPendingSearch()
        XCTAssertEqual(model.state.outcome?.failure?.message, "Search returned duplicate or invalid occurrences.")
        XCTAssertEqual(model.state.entries, [])
        XCTAssertTrue(model.state.canRetry)

        service.answer = { _ in BrowseFixture.page("other", [BrowseFixture.result(1, "Alien")]) }
        await model.retry()
        XCTAssertEqual(model.state.outcome?.failure?.message, "Search response belongs to a different query.")

        service.answer = { request in
            .failure(MediaSearchFailure(query: request.text, kind: .networkOffline, message: "No connection.", retryable: true))
        }
        await model.retry()
        XCTAssertEqual(model.state.outcome?.failure?.kind, .networkOffline)
        XCTAssertEqual(MediaSearchFailureKind.networkOffline.title, "Search is offline")
    }

    /// The server's return reaches every destination of Browse, also those
    /// no page shows, and none of them reads what it has already.
    @MainActor
    func testTheServersReturnReadsEveryDestinationTheOutageLeftUnread() async throws {
        let catalog = BrowseFixtureCatalog(), feed = BrowseFixtureHome(), service = BrowseFixtureSearch()
        let store = BrowseStore(catalog: catalog, home: feed, search: service, images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        let home = try XCTUnwrap(store.home), search = try XCTUnwrap(store.search)
        catalog.answer = { _, _ in .failure("No connection.") }
        feed.outcome = .failure("No connection.")
        service.answer = { request in
            .failure(MediaSearchFailure(query: request.text, kind: .networkOffline, message: "No connection.", retryable: true))
        }
        await store.library.loadIfNeeded()
        await home.loadIfNeeded()
        search.editQuery("heat")
        await search.runPendingSearch()
        XCTAssertEqual(store.library.controls.error, "No connection.")
        XCTAssertEqual(home.presentation.status, .error)
        XCTAssertEqual(search.state.outcome?.failure?.kind, .networkOffline)

        catalog.answer = nil
        feed.outcome = .ready(BrowseFixture.homeSnapshot)
        service.answer = { request in BrowseFixture.page(request.text, [BrowseFixture.result(1, "Heat")]) }
        store.restored()
        let back = await BrowseFixture.settle {
            store.library.currentPage != nil && home.presentation.status == .ready && search.state.entries.count == 1
        }
        XCTAssertTrue(back)
        XCTAssertNil(store.library.controls.error)

        let reads = (catalog.queries.count, feed.reads, service.requests.count)
        store.restored()
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(catalog.queries.count, reads.0)
        XCTAssertEqual(feed.reads, reads.1)
        XCTAssertEqual(service.requests.count, reads.2)
    }

    @MainActor
    func testLoadMoreAppendsAndAFailureKeepsTheLoadedRows() async {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        service.answer = { request in
            BrowseFixture.page(request.text, [BrowseFixture.result(1, "One"), BrowseFixture.result(2, "Two")],
                               next: "c1", total: 4)
        }
        model.editQuery("heat")
        await model.runPendingSearch()
        XCTAssertTrue(model.state.canLoadMore)

        service.answer = { request in
            .failure(MediaSearchFailure(query: request.text, kind: .server, message: "Busy.", retryable: true))
        }
        await model.loadMore()
        XCTAssertEqual(service.requests.last?.cursor, "c1")
        XCTAssertEqual(model.state.entries.count, 2, "A failed page keeps the rows already loaded")
        XCTAssertEqual(model.state.appendError?.message, "Busy.")
        XCTAssertTrue(model.state.canRetry)
        XCTAssertFalse(model.state.canLoadMore)

        service.answer = { request in
            BrowseFixture.page(request.text, [BrowseFixture.result(3, "Three")], next: "c1", total: 4)
        }
        await model.retry()
        XCTAssertEqual(model.state.appendError?.message, "Search page changed. Retry the current page.",
                       "A page that points back at its own cursor is refused")

        service.answer = { request in
            BrowseFixture.page(request.text, [BrowseFixture.result(3, "Three"), BrowseFixture.result(4, "Four")], total: 4)
        }
        await model.retry()
        XCTAssertEqual(service.requests.last?.cursor, "c1")
        XCTAssertEqual(model.state.entries.count, 4)
        XCTAssertNil(model.state.appendError)
        XCTAssertFalse(model.state.canLoadMore)
    }

    @MainActor
    func testARowNearTheEndReadsTheNextPageOnce() async {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        service.answer = { request in
            BrowseFixture.page(request.text, (1...6).map { BrowseFixture.result($0, "Title \($0)") },
                               next: request.cursor == nil ? "c1" : nil, total: 7)
        }
        model.editQuery("title")
        await model.runPendingSearch()
        await model.rowAppeared(model.state.entries[0].key)
        XCTAssertEqual(service.requests.count, 1, "A row far from the end reads nothing")
        service.answer = { request in BrowseFixture.page(request.text, [BrowseFixture.result(7, "Title 7")], total: 7) }
        await model.rowAppeared(model.state.entries[4].key)
        XCTAssertEqual(service.requests.count, 2)
        XCTAssertEqual(model.state.entries.count, 7)
        await model.rowAppeared(model.state.entries[6].key)
        XCTAssertEqual(service.requests.count, 2, "Without a next page nothing more is read")
    }

    @MainActor
    func testAnotherTabSearchesAgainAndAStaleAnswerIsDropped() async {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        service.answer = { request in
            BrowseFixture.page(request.text, [BrowseFixture.result(request.tab == .movies ? 1 : 21, request.tab.label,
                                                                   kind: request.tab == .movies ? .movie : .series)])
        }
        model.editQuery("the")
        service.holdNext = true
        let first = Task { await model.runPendingSearch() }
        let held = await BrowseFixture.settle { service.heldCount == 1 }
        XCTAssertTrue(held)
        XCTAssertEqual(model.state.phase, .loadingFirst)

        model.selectTab(.series)
        await model.runPendingSearch()
        service.releaseHeld()
        await first.value
        XCTAssertEqual(service.requests.map(\.tab), [.movies, .series])
        XCTAssertEqual(model.state.tab, .series)
        XCTAssertEqual(model.route(forEntry: model.state.entries[0].key)?.kind, .series, "The movies answer is dropped")
    }

    @MainActor
    func testCollectionDraftIsIndependentAcrossTypingCancellationAndDetailReturn() async throws {
        let service = BrowseFixtureSearch()
        let search = boundModel(service)
        let builder = CollectionBuilderModel(service: service)
        service.answer = { request in BrowseFixture.page(request.text, [BrowseFixture.result(1, "Heat")]) }
        let first = pick(5, "Thief")
        let second = pick(25, "Miami Vice", kind: .series)
        service.discoverAnswer = { text in
            .ready(CollectionDraft(query: text, picks: [first, second], coverage: "Two", reviewID: UUID()))
        }
        search.editQuery("Heat")
        await search.runPendingSearch()
        builder.idea = "  Night in Chicago  "
        await builder.prepare()
        XCTAssertEqual(service.discoveries, [])
        XCTAssertEqual(service.requests.map(\.text), ["Heat"])

        service.holdNext = true
        let running = Task { await builder.build() }
        let held = await BrowseFixture.settle { service.heldCount == 1 }
        XCTAssertTrue(held)
        XCTAssertTrue(builder.building)
        await builder.build()
        XCTAssertEqual(service.discoveries, ["Night in Chicago"])
        search.editQuery("Crime")
        await search.runPendingSearch()
        let searched = search.state.entries
        builder.cancel()
        service.releaseHeld()
        await running.value
        XCTAssertNil(builder.page, "A cancelled reply can never replace the active draft")
        XCTAssertFalse(builder.building)

        await builder.build()
        XCTAssertEqual(builder.picks, [first, second])
        builder.toggle(second)
        builder.leave()
        builder.presented = true
        XCTAssertEqual(builder.count, 1)
        XCTAssertEqual(search.state.query, "Crime")
        XCTAssertEqual(search.state.entries, searched)
        XCTAssertEqual(service.requests.map(\.text), ["Heat", "Crime"])
        builder.toggle(first)
        builder.reviewSave()
        XCTAssertFalse(builder.showSave, "An empty selection cannot be saved")
        builder.toggle(second)
        builder.reviewSave()
        XCTAssertTrue(builder.showSave)
        builder.toggle(first)
        XCTAssertEqual(builder.count, 1, "The confirmed list is stable while naming it")
        XCTAssertFalse(builder.canSave)
        builder.title = "After dark"
        XCTAssertTrue(builder.canSave)
        builder.editPicks()
        builder.toggle(first)
        XCTAssertEqual(builder.count, 2)
        builder.reset()
        XCTAssertTrue(builder.trimmed.isEmpty)
        XCTAssertTrue(builder.excluded.isEmpty)
        XCTAssertEqual(search.state.entries, searched)
    }

    private func pick(_ number: Int, _ name: String, kind: BrowseMediaKind = .movie) -> DraftPick {
        let route = BrowseDetailRoute(kind: kind, media: BrowseFixture.id(number),
                                      library: kind == .movie ? BrowseFixture.movies.id : BrowseFixture.shows.id)
        return DraftPick(route: route, title: name, subtitle: "2001")
    }

    @MainActor
    func testDraftRejectsUnavailableServicesAndInvalidPicks() async {
        let service = BrowseFixtureSearch()
        service.supportsDiscovery = false
        let builder = CollectionBuilderModel(service: service)
        builder.idea = "crime"
        await builder.prepare()
        await builder.build()
        XCTAssertTrue(service.discoveries.isEmpty)
        service.supportsDiscovery = true
        let movie = pick(2, "Heat")
        let episode = pick(3, "Pilot", kind: .episode)
        for invalid in [[movie, movie], [episode]] {
            service.discoverAnswer = { query in
                .ready(CollectionDraft(query: query, picks: invalid, coverage: "One"))
            }
            await builder.build()
            XCTAssertNotNil(builder.message)
            XCTAssertNil(builder.page)
        }
        builder.idea = String(repeating: "é", count: 1025)
        XCTAssertFalse(builder.canBuild)
    }

    @MainActor
    func testRefinementPreservesRemovalsAndRejectsLateOrInvalidReviews() async {
        let service = BrowseFixtureSearch()
        let model = CollectionBuilderModel(service: service)
        let first = UUID()
        let second = UUID()
        let heat = pick(1, "Heat")
        let thief = pick(5, "Thief")
        service.discoverAnswer = { text in
            .ready(CollectionDraft(query: text, picks: [heat], coverage: "One", reviewID: first))
        }
        service.changeAnswer = { text, review, instruction in
            XCTAssertEqual(review, first)
            return .ready(CollectionDraft(query: text, picks: [thief], coverage: "One", reviewID: second,
                                          lastChange: instruction))
        }
        model.idea = "crime"
        await model.build()
        model.toggle(heat)
        service.holdNext = true
        model.instruction = "Something older"
        let pending = Task { await model.refine(first) }
        let held = await BrowseFixture.settle { service.heldCount == 1 }
        XCTAssertTrue(held)
        model.cancel()
        service.releaseHeld()
        await pending.value
        XCTAssertEqual(model.picks, [heat])
        XCTAssertEqual(model.page?.reviewID, first)
        XCTAssertEqual(model.count, 0)

        service.changeAnswer = { _, _, _ in .ready(CollectionDraft(query: "unrelated", picks: [], coverage: "")) }
        model.instruction = "Less violence"
        await model.refine(first)
        XCTAssertNotNil(model.message)
        XCTAssertEqual(model.picks, [heat])
        service.changeAnswer = { text, _, instruction in
            .ready(CollectionDraft(query: text, picks: [thief, heat], coverage: "Two",
                                   reviewID: second, lastChange: instruction))
        }
        model.instruction = "  More heists  "
        await model.refine(first)
        XCTAssertEqual(model.page?.reviewID, second)
        XCTAssertEqual(model.page?.lastChange, "More heists")
        XCTAssertEqual(model.excluded, [heat.route])
        XCTAssertEqual(model.count, 1)
        XCTAssertNil(model.message)
        model.instruction = "Outdated"
        await model.refine(first)
        model.instruction = String(repeating: "é", count: 257)
        await model.refine(second)
        XCTAssertEqual(service.changes, ["Something older", "Less violence", "More heists"])
        XCTAssertEqual(service.discoveries, ["crime"])
    }

    @MainActor
    func testBindingKeepsTheQueryForTheSameAccountOnly() async {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        model.editQuery("heat")
        model.bind(BrowseFixture.authority(epoch: 2))
        XCTAssertEqual(model.state.query, "heat")
        XCTAssertEqual(model.state.phase, .idle)
        model.bind(nil)
        XCTAssertEqual(model.state.query, "heat", "A not-ready trip (an outage, a reconnect) keeps the query")
        model.bind(BrowseFixture.authority(epoch: 3))
        XCTAssertEqual(model.state.query, "heat", "The same account after a not-ready trip keeps it")
        model.bind(BrowseFixture.authority(account: "account-b"))
        XCTAssertEqual(model.state.query, "", "Another account never sees this query")
        model.forget()
        XCTAssertEqual(model.state.phase, .unavailable, "A sign-out forgets the search")
    }

    @MainActor
    func testOnlyResolvedRowsOpenDetails() async throws {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        let miss = MediaSearchRow.cacheMiss(MediaSearchCacheMiss(
            kind: .movie, media: BrowseFixture.id(9), title: "Missing", message: "Not in the library cache yet.",
            retryable: true, attemptedLibraries: [BrowseFixture.movies.id]))
        service.answer = { request in
            .results(MediaSearchPage(query: request.text, rows: [BrowseFixture.result(1, "Heat"), miss], staleCache: true))
        }
        model.editQuery("heat")
        await model.runPendingSearch()
        XCTAssertEqual(model.state.outcome?.page?.staleCache, true)
        XCTAssertEqual(model.route(forEntry: model.state.entries[0].key),
                       BrowseDetailRoute(kind: .movie, media: BrowseFixture.id(1), library: BrowseFixture.movies.id))
        XCTAssertNil(model.route(forEntry: model.state.entries[1].key))
    }

    @MainActor
    func testTheShellEnvelopeCarriesTheSearchDraft() async throws {
        let fixture = try XCTUnwrap(PresentationCorpus.fixtures("navigation").first { $0.name == "envelope_round_trip.json" })
        let stored: ShellEnvelope = try decode(field(fixture.json, "envelope"))
        let before = BrowseStore(catalog: BrowseFixtureCatalog(), search: BrowseFixtureSearch(), images: BrowseFixtureImages())
        before.bind(BrowseFixture.authority())
        let search = try XCTUnwrap(before.search)
        search.editQuery("Wörk ✓")
        search.selectTab(.series)
        before.viewports.record(BrowseViewport(item: "search-row:x", index: 2), for: search.state.viewportKey)
        XCTAssertEqual(before.anchor(for: .search)?.item, "search-row:x")

        let updated = before.envelope(updating: stored)
        XCTAssertEqual(updated.searchQuery, "Wörk ✓")
        XCTAssertEqual(updated.searchResultTab, "Series")
        let decoded = try XCTUnwrap(shellEnvelopeDecode(bytes: try XCTUnwrap(shellEnvelopeEncode(envelope: updated))))

        let after = BrowseStore(catalog: BrowseFixtureCatalog(), search: BrowseFixtureSearch(), images: BrowseFixtureImages())
        after.bind(BrowseFixture.authority())
        after.adopt(decoded)
        XCTAssertEqual(after.search?.state.query, "Wörk ✓")
        XCTAssertEqual(after.search?.state.tab, .series)
        XCTAssertEqual(after.anchor(for: .search)?.item, "search-row:x", "The same query and tab restore the same row")

        let bare = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        XCTAssertEqual(bare.envelope(updating: stored).searchQuery, stored.searchQuery, "Without Search the draft passes through")
    }
}
