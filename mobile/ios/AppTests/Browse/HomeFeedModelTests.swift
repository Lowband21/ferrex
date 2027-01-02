import XCTest
import FerrexPresentationCore
@testable import FerrexClient

/// Home's projection and owner (HOME-01, -02, -04, -11): rows only from the
/// server, filtered and ordered as Android does, Continue Watching opening the
/// server's target, refreshes that never shift retained rows, and taps resolved
/// against the rows on screen.
final class HomeFeedModelTests: XCTestCase {
    @MainActor
    private func loadedStore(_ feed: BrowseFixtureHome, player: BrowseFixturePlayer? = nil) async -> BrowseStore {
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), home: feed, images: BrowseFixtureImages(), playback: player)
        store.bind(BrowseFixture.authority())
        await store.home?.loadIfNeeded()
        return store
    }

    @MainActor
    func testRowsComeOnlyFromTheServerFilteredAndOrdered() async throws {
        let store = await loadedStore(BrowseFixtureHome())
        let presentation = try XCTUnwrap(store.home?.presentation)
        XCTAssertEqual(presentation.status, .ready)
        XCTAssertEqual(presentation.title, "Home")
        XCTAssertEqual(presentation.message, "")
        XCTAssertEqual(presentation.rows.map(\.key), ["collection_abc", "continue_watching", "collection_down", "collection_empty"],
                       "Pinned first, then position; hidden, folded and unplaced rows are left out")
        let rows = Dictionary(uniqueKeysWithValues: presentation.rows.map { ($0.key, $0) })
        XCTAssertEqual(rows["collection_abc"]?.subtitle, "Picked for you · Preview · 2 items")
        XCTAssertEqual(rows["collection_down"]?.subtitle, "Collection rules changed")
        XCTAssertEqual(rows["collection_empty"]?.subtitle, "No items in this row")
        XCTAssertEqual(rows["continue_watching"]?.subtitle, "")
        XCTAssertEqual(rows["collection_down"]?.cards, [])
        XCTAssertEqual(rows["collection_abc"]?.cards.map(\.title), ["Alien", "Zodiac"], "Membership is the server's order")
    }

    @MainActor
    func testChannelPlacementsStayInServerOrderAndNeverBecomeMediaRequests() async throws {
        let feed = BrowseFixtureHome()
        var recent = BrowseFixture.continueRow
        var shelf = HomeFeedRow(key: "channels", kind: .channels, title: "Channels", position: 1, state: .ready)
        let series = HomeGuideCard(id: "one", title: "Lunch", personal: true, poster: nil, backdrop: nil, resumeIndex: 1)
        let movies = HomeGuideCard(id: "two", title: "Noir", personal: false, poster: nil, backdrop: nil, resumeIndex: 2)
        shelf.channels = [movies, series]
        recent.channels = [movies, series]
        feed.outcome = .ready(HomeSnapshot(rows: [shelf, recent]))
        let store = await loadedStore(feed)
        let home = try XCTUnwrap(store.home)
        let rows = home.presentation.rows
        XCTAssertEqual(rows.map(\.key), [recent.key, shelf.key])
        XCTAssertEqual(rows[1].rail.map(\.id), [movies.key, series.key])
        XCTAssertEqual(rows[0].rail.map(\.id), ["cw-1", series.key, movies.key, "cw-2"])
        XCTAssertTrue(home.canOpenChannel(series, in: shelf.key))
        XCTAssertTrue(home.canOpenChannel(movies, in: recent.key))
        XCTAssertNil(home.playRequest(row: recent.key, card: series.key))
        XCTAssertNil(home.route(row: shelf.key, card: movies.key))
        home.invalidate()
        XCTAssertFalse(home.canOpenChannel(series, in: shelf.key))
        feed.outcome = .ready(BrowseFixture.homeSnapshot)
        await home.refresh()
        XCTAssertFalse(home.canOpenChannel(movies, in: recent.key))
    }

    @MainActor
    func testContinueWatchingOpensTheServerTargetWithItsCaption() async throws {
        let player = BrowseFixturePlayer()
        let store = await loadedStore(BrowseFixtureHome(), player: player)
        let home = try XCTUnwrap(store.home)
        let row = try XCTUnwrap(home.presentation.rows.first { $0.key == "continue_watching" })
        let wire = try XCTUnwrap(row.cards.first)
        let episode = BrowseDetailRoute(kind: .episode, media: BrowseFixture.id(32), series: BrowseFixture.id(31),
                                        library: BrowseFixture.shows.id)
        XCTAssertEqual(wire.open, episode, "Continue Watching opens the server's action target")
        XCTAssertEqual(wire.playLabel, "Resume")
        XCTAssertEqual(wire.resumeLabel, "Resume · 1:02:03")
        XCTAssertEqual(wire.progressLabel, "42% watched")
        XCTAssertEqual(wire.progress, 0.42)
        XCTAssertEqual(wire.subtitle, "S1 · E3")
        XCTAssertEqual(home.playRequest(row: row.key, card: wire.key),
                       BrowsePlayRequest(route: episode, hint: .resume, source: .homeContinueWatching))

        let heat = try XCTUnwrap(row.cards.last)
        XCTAssertNil(heat.open)
        XCTAssertNil(heat.play, "A target the cache has not resolved cannot play")
        XCTAssertEqual(heat.subtitle, "Details unavailable")
        XCTAssertEqual(heat.resumeLabel, "Resume · 10:00")
        XCTAssertNil(home.playRequest(row: row.key, card: heat.key))

        XCTAssertEqual(home.playRequest(row: "collection_abc", card: "alien")?.source, .homeShelf)
        XCTAssertNil(home.playRequest(row: "collection_abc", card: "zodiac"), "No server hint, no Play")
    }

    @MainActor
    func testStatusCopyFollowsTheFeed() async throws {
        let feed = BrowseFixtureHome()
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), home: feed, images: BrowseFixtureImages())
        let home = try XCTUnwrap(store.home)
        XCTAssertEqual(home.presentation.status, .unbound)
        XCTAssertEqual(home.presentation.title, "Loading Home")
        await home.loadIfNeeded()
        XCTAssertEqual(feed.reads, 0, "Nothing is read while unbound")

        store.bind(BrowseFixture.authority())
        feed.outcome = .unsupported
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.title, "Home service unavailable")
        XCTAssertEqual(home.presentation.message, "This server does not provide a supported Home service.")

        feed.outcome = .ready(HomeSnapshot(rows: [HomeFeedRow(key: "channels", kind: .channels, title: "Channels",
                                                             position: 0, state: .ready)]))
        await home.refresh()
        XCTAssertEqual(home.presentation.title, "No visible Home rows")
        XCTAssertEqual(home.presentation.message, "Your saved Home preferences have no visible rows.")

        feed.outcome = .ready(BrowseFixture.homeSnapshot)
        await home.refresh()
        feed.outcome = .failure("Home could not be read. Retry explicitly.")
        await home.refresh()
        XCTAssertEqual(home.presentation.status, .error)
        XCTAssertEqual(home.presentation.title, "Home could not be loaded")
        XCTAssertEqual(home.presentation.message, "Home could not be read. Retry explicitly.")
        XCTAssertEqual(home.presentation.rows.count, 4, "The last rows stay visible under the error")

        feed.outcome = .ready(HomeSnapshot(rows: [BrowseFixture.pickedRow], notice: "A previous Home change needs explicit recovery."))
        await home.refresh()
        XCTAssertEqual(home.presentation.message, "A previous Home change needs explicit recovery.")
    }

    /// Home is read again once the server is back, but only if its last read
    /// got no answer. A refusal was one.
    @MainActor
    func testTheServersReturnReadsHomeAgainOnlyAfterAReadWithoutAnAnswer() async throws {
        let feed = BrowseFixtureHome()
        let store = await loadedStore(feed)
        let home = try XCTUnwrap(store.home)
        await home.restored()
        XCTAssertEqual(feed.reads, 1, "Nothing was left unread")

        feed.outcome = .failure("The server did not answer")
        await home.refresh()
        XCTAssertEqual(home.presentation.status, .error)
        await home.restored()
        XCTAssertEqual(feed.reads, 3)
        XCTAssertEqual(home.presentation.status, .error, "Still no answer")
        feed.outcome = .ready(BrowseFixture.homeSnapshot)
        await home.restored()
        XCTAssertEqual(feed.reads, 4)
        XCTAssertEqual(home.presentation.status, .ready)
        XCTAssertEqual(home.presentation.rows.count, 4)

        feed.outcome = .refused("Not for this account")
        await home.refresh()
        await home.restored()
        XCTAssertEqual(feed.reads, 5)
    }

    @MainActor
    func testARefreshKeepsRowsAndDropsAnAnswerFromAnotherBinding() async throws {
        let feed = BrowseFixtureHome()
        let store = await loadedStore(feed)
        let home = try XCTUnwrap(store.home)
        feed.holdNext = true
        let refreshing = Task { await home.refresh() }
        let held = await BrowseFixture.settle { feed.heldCount == 1 }
        XCTAssertTrue(held)
        XCTAssertEqual(home.presentation.status, .ready, "A refresh never inserts a loading band over retained rows")
        XCTAssertEqual(home.presentation.rows.count, 4)

        store.bind(BrowseFixture.authority(account: "account-b"))
        XCTAssertEqual(home.presentation.rows, [], "Another account never sees these rows")
        XCTAssertEqual(home.presentation.status, .loading)
        feed.releaseHeld()
        await refreshing.value
        XCTAssertEqual(home.presentation.rows, [], "The first account's answer is dropped")

        feed.outcome = .ready(HomeSnapshot(rows: [BrowseFixture.pickedRow]))
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.rows.map(\.key), ["collection_abc"])
    }

    @MainActor
    func testInvalidationSupersedesAnEarlierReadEvenIfTheBindingDidNotChange() async throws {
        let feed = BrowseFixtureHome()
        let store = await loadedStore(feed)
        let home = try XCTUnwrap(store.home)
        let before = home.presentation.rows
        feed.holdNext = true
        let earlier = Task { await home.refresh() }
        let held = await BrowseFixture.settle { feed.heldCount == 1 }
        XCTAssertTrue(held)
        home.invalidate()
        feed.outcome = .ready(HomeSnapshot(rows: [BrowseFixture.pickedRow]))
        feed.releaseHeld()
        await earlier.value
        XCTAssertEqual(home.presentation.rows, before)
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.rows.map(\.key), ["collection_abc"])
        XCTAssertEqual(feed.reads, 3)
    }

    @MainActor
    func testInvalidateReadsAgainOnTheNextAppearance() async throws {
        let feed = BrowseFixtureHome()
        let store = await loadedStore(feed)
        let home = try XCTUnwrap(store.home)
        await home.loadIfNeeded()
        XCTAssertEqual(feed.reads, 1)
        home.invalidate()
        await home.loadIfNeeded()
        XCTAssertEqual(feed.reads, 2)
    }

    @MainActor
    func testTapsResolveAgainstTheRowsOnScreen() async throws {
        let feed = BrowseFixtureHome()
        let store = await loadedStore(feed)
        let home = try XCTUnwrap(store.home)
        XCTAssertEqual(home.route(row: "collection_abc", card: "alien"),
                       BrowseDetailRoute(kind: .movie, media: BrowseFixture.id(34), library: BrowseFixture.movies.id))
        XCTAssertEqual(home.collection(row: "collection_abc"), BrowseFixture.id(77))
        XCTAssertNil(home.collection(row: "continue_watching"))

        feed.outcome = .ready(HomeSnapshot(rows: [BrowseFixture.continueRow]))
        await home.refresh()
        XCTAssertNil(home.route(row: "collection_abc", card: "alien"), "A card no longer on screen opens nothing")
        XCTAssertNil(home.collection(row: "collection_abc"))
    }

    @MainActor
    func testTheStoreAnchorsHomeOnlyWhenAFeedIsInjected() async throws {
        let store = await loadedStore(BrowseFixtureHome())
        XCTAssertNil(store.anchor(for: .home))
        store.viewports.record(BrowseViewport(item: "continue_watching", index: 1), for: HomeScreen.viewportKey)
        XCTAssertEqual(store.anchor(for: .home), ViewportAnchor(item: "continue_watching", index: 1, offset: 0))

        let bare = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        XCTAssertNil(bare.home)
        bare.viewports.record(BrowseViewport(item: "continue_watching", index: 1), for: HomeScreen.viewportKey)
        XCTAssertNil(bare.anchor(for: .home))
    }
}
