import XCTest
import FerrexPresentationCore
@testable import FerrexClient

@MainActor
private final class HomeNavigator: BrowseNavigator {
    var caller = CallerToken(frame: 7, visit: 3, epoch: 1)
    var opened: [(route: BrowseDetailRoute, title: String?, caller: CallerToken, anchor: ViewportAnchor?)] = []

    func openDetail(_ route: BrowseDetailRoute, title: String?, caller: CallerToken, leaving anchor: ViewportAnchor?) {
        opened.append((route, title, caller, anchor))
    }

    func openCollection(_ collection: BrowseID, title: String?, caller: CallerToken, leaving anchor: ViewportAnchor?) {
        XCTFail("A Home card should only navigate to detail")
    }
}

final class HomeCardActionTests: XCTestCase {
    @MainActor
    func testCardHandlersKeepTheEpisodePlaybackCallerAndLeavingAnchor() async throws {
        let feed = BrowseFixtureHome()
        let player = BrowseFixturePlayer()
        let navigator = HomeNavigator()
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), home: feed, images: BrowseFixtureImages(), playback: player)
        store.bind(BrowseFixture.authority())
        let model = try XCTUnwrap(store.home)
        await model.loadIfNeeded()
        let row = try XCTUnwrap(model.presentation.rows.first { $0.kind == .continueWatching })
        store.viewports.record(BrowseViewport(item: row.key, index: 1), for: HomeScreen.viewportKey)
        let actions = HomeCardActions(row: row.key, store: store, model: model, navigator: navigator)
        let card = try XCTUnwrap(row.cards.first)
        let open = try XCTUnwrap(actions.open(card))
        let play = try XCTUnwrap(actions.play(card))
        let connections = actions.connections(card)
        XCTAssertTrue(connections())
        let unavailable = try XCTUnwrap(row.cards.last)
        XCTAssertNil(actions.open(unavailable))
        XCTAssertFalse(actions.connections(unavailable)())
        XCTAssertNil(actions.play(unavailable))
        open()
        let route = BrowseDetailRoute(kind: .episode, media: BrowseFixture.id(32), series: BrowseFixture.id(31),
                                      library: BrowseFixture.shows.id)
        let selected = try XCTUnwrap(navigator.opened.first)
        XCTAssertEqual(selected.route, route)
        XCTAssertEqual(selected.title, card.title)
        XCTAssertEqual(selected.caller, navigator.caller)
        XCTAssertEqual(selected.anchor, ViewportAnchor(item: row.key, index: 1, offset: 0))
        play()
        let played = await BrowseFixture.settle { player.requests.count == 1 }
        XCTAssertTrue(played)
        XCTAssertEqual(player.requests, [BrowsePlayRequest(route: route, hint: .resume, source: .homeContinueWatching)])

        // Play leaves the current actor. Another frame can take over before it begins.
        play()
        navigator.caller = CallerToken(frame: 8, visit: 4, epoch: 1)
        // A button from the leaving view cannot adopt the caller that replaced it.
        XCTAssertFalse(connections())
        open()
        play()
        for _ in 0..<4 { await Task.yield() }
        XCTAssertEqual(navigator.opened.count, 1)
        XCTAssertEqual(player.requests.count, 1)
        navigator.caller = selected.caller
        store.bind(BrowseFixture.authority(account: "another"))
        await model.loadIfNeeded()
        XCTAssertFalse(connections())
        open()
        play()
        for _ in 0..<4 { await Task.yield() }
        XCTAssertEqual(navigator.opened.count, 1, "An identical row in a different account cannot reuse the handler")
        XCTAssertEqual(player.requests.count, 1)
    }

    @MainActor
    func testAReusedRowAndCardKeyCannotOpenAReplacementEpisodeThroughAnOldTap() async throws {
        let feed = BrowseFixtureHome()
        let navigator = HomeNavigator()
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), home: feed, images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        let model = try XCTUnwrap(store.home)
        await model.loadIfNeeded()
        let row = try XCTUnwrap(model.presentation.rows.first { $0.kind == .continueWatching })
        let actions = HomeCardActions(row: row.key, store: store, model: model, navigator: navigator)
        let card = try XCTUnwrap(row.cards.first)
        XCTAssertNil(actions.play(card), "A store without a player uses the detail route")
        let old = try XCTUnwrap(actions.open(card))
        let oldConnections = actions.connections(card)
        let target = BrowseMediaRef(kind: .episode, media: BrowseFixture.id(49), series: BrowseFixture.id(31),
                                    library: BrowseFixture.shows.id)
        let next = HomeFeedItem(id: card.key, media: card.item.media, title: card.title,
                                playback: HomePlayback(target: target, hint: .nextEpisode))
        feed.outcome = .ready(HomeSnapshot(rows: [
            HomeFeedRow(key: row.key, kind: row.kind, title: row.title, position: 0, state: .ready, items: [next]),
        ]))
        await model.refresh()
        old()
        XCTAssertFalse(oldConnections())
        XCTAssertTrue(navigator.opened.isEmpty)
        let replacement = try XCTUnwrap(model.presentation.rows.first?.cards.first)
        let open = try XCTUnwrap(actions.open(replacement))
        open()
        XCTAssertEqual(navigator.opened.map(\.route), [try XCTUnwrap(target.route)])
    }
}
