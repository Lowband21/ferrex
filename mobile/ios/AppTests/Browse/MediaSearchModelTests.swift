import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// Search's state machine on the scripted service (SRCH-01, -02, -04, -05,
/// -08): phases from two characters, the server's order, pages whose failures
/// keep loaded rows, explicit Discover with a cancel that restores the search,
/// and answers fenced by query, tab, mode and binding.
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
        XCTAssertFalse(model.state.canDiscover)
        model.editQuery("h")
        XCTAssertEqual(model.state.phase, .keepTyping)
        await model.runPendingSearch()
        XCTAssertEqual(service.requests, [])

        let revision = model.pendingRevision
        model.editQuery("he")
        XCTAssertGreaterThan(model.pendingRevision, revision)
        XCTAssertEqual(model.state.phase, .idle)
        XCTAssertTrue(model.state.canDiscover)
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
    func testDiscoverIsExplicitAndCancelRestoresTheSearch() async throws {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        service.answer = { request in BrowseFixture.page(request.text, [BrowseFixture.result(1, "Heat")]) }
        service.discoverAnswer = { text in
            BrowseFixture.page(text, [BrowseFixture.result(5, "Thief"), BrowseFixture.result(25, "Miami Vice", kind: .series)])
        }
        model.editQuery("crime")
        await model.runPendingSearch()
        let searched = model.state.entries
        XCTAssertEqual(service.discoveries, [], "Typing never starts Discover")

        service.holdNext = true
        let running = Task { await model.discover() }
        let held = await BrowseFixture.settle { service.heldCount == 1 }
        XCTAssertTrue(held)
        XCTAssertEqual(model.state.mode, .discovery)
        XCTAssertEqual(model.state.discoveryStatus, .running)
        XCTAssertTrue(model.state.canCancelDiscovery)

        model.cancelDiscovery()
        XCTAssertEqual(model.state.mode, .search)
        XCTAssertEqual(model.state.discoveryStatus, .cancelled)
        XCTAssertEqual(model.state.entries, searched, "Cancel brings back the search it replaced")
        service.releaseHeld()
        await running.value
        XCTAssertEqual(model.state.mode, .search, "The cancelled run's answer is dropped")

        await model.discover()
        XCTAssertEqual(service.discoveries, ["crime", "crime"])
        XCTAssertEqual(model.state.discoveryStatus, .complete)
        XCTAssertTrue(model.state.canRerunDiscovery)
        XCTAssertEqual(model.state.entries.count, 1, "Discover shows the movies tab's results")
        let requests = service.requests.count
        model.selectTab(.series)
        XCTAssertEqual(model.route(forEntry: model.state.entries[0].key)?.kind, .series)
        XCTAssertEqual(service.requests.count, requests, "Another tab of a Discover run reads nothing")

        service.discoverAnswer = { text in BrowseFixture.page(text, [BrowseFixture.result(5, "Thief")], next: "more") }
        await model.rerunDiscovery()
        XCTAssertEqual(model.state.outcome?.failure?.message, "Discovery did not return a terminal result.")
        XCTAssertEqual(model.state.discoveryStatus, .failed)

        let quiet = BrowseFixtureSearch()
        quiet.supportsDiscovery = false
        let plain = boundModel(quiet)
        plain.editQuery("crime")
        XCTAssertFalse(plain.state.canDiscover, "A server without Discover offers none")
    }

    @MainActor
    func testFollowUpKeepsTheReviewThroughCancellationAndRejectsOldParents() async {
        let service = BrowseFixtureSearch()
        let model = boundModel(service)
        let first = UUID()
        let second = UUID()
        service.discoverAnswer = { text in
            .results(MediaSearchPage(query: text, rows: [BrowseFixture.result(1, "Heat")],
                                     discovery: MediaDiscoveryNotes(coverage: "One match", reviewID: first)))
        }
        service.changeAnswer = { text, review, instruction in
            XCTAssertEqual(review, first)
            return .results(MediaSearchPage(query: text, rows: [BrowseFixture.result(5, "Thief")],
                discovery: MediaDiscoveryNotes(coverage: "One match", reviewID: second, lastChange: instruction)))
        }
        model.editQuery("crime")
        await model.discover()
        let previous = model.state.entries
        XCTAssertEqual(previous.count, 1)
        service.holdNext = true
        let pending = Task { await model.followUp(review: first, instruction: "Something older") }
        let held = await BrowseFixture.settle { service.heldCount == 1 }
        XCTAssertTrue(held)
        model.cancelDiscovery()
        service.releaseHeld()
        await pending.value
        XCTAssertEqual(model.state.entries, previous)
        XCTAssertEqual(model.state.outcome?.page?.discovery?.reviewID, first)
        service.changeAnswer = { _, _, _ in .noResults(query: "unrelated request") }
        await model.followUp(review: first, instruction: "Less violence")
        XCTAssertNotNil(model.state.followUpError)
        XCTAssertEqual(model.state.entries, previous)
        service.changeAnswer = { text, _, instruction in
            .results(MediaSearchPage(query: text, rows: [],
                discovery: MediaDiscoveryNotes(coverage: "No matches", reviewID: second, lastChange: instruction)))
        }
        await model.followUp(review: first, instruction: "  Before 1920  ")
        XCTAssertEqual(model.state.outcome?.page?.discovery?.reviewID, second)
        XCTAssertEqual(model.state.outcome?.page?.discovery?.lastChange, "Before 1920")
        XCTAssertNil(model.state.followUpError)
        await model.followUp(review: first, instruction: "Outdated")
        await model.followUp(review: second, instruction: String(repeating: "é", count: 257))
        XCTAssertEqual(service.changes, ["Something older", "Less violence", "Before 1920"])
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
