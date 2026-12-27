import XCTest
import SwiftUI
import FerrexPresentationCore
@testable import FerrexClient

/// More actions that record which view they were asked for and which ran.
@MainActor
@Observable
final class ShellFakeMenu: ShellMenuSource {
    private(set) var views: [NavView] = []
    var actions: [ShellMenuAction] = []
    var performed: [String] = []

    func menuActions(for view: NavView) -> [ShellMenuAction] {
        views.append(view)
        return actions
    }
}

@MainActor
@Observable
final class ShellFakeConnection: ShellConnectionSource {
    var indicator: ShellConnectionIndicator?
}

final class ShellChromeTests: XCTestCase {
    /// The whole shell draws in every chrome state (Home with its indicator and
    /// menu, a detail page with the shell's Back while no detail services are
    /// injected and without it once the page draws its own, a collection with Back, an
    /// open playback layer with the Now Playing bar) and asks the menu slot about
    /// the frame on top whenever the header is drawn; VoiceOver's escape gesture
    /// follows the edge swipe's policy, doing nothing at Home.
    @MainActor
    func testChromeDrawsEveryStateAndAsksItsSlotsAboutTheFrameOnTop() {
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let menu = ShellFakeMenu()
        let connection = ShellFakeConnection()
        let player = ShellFakePlayback()
        menu.actions = [ShellMenuAction(id: "manage-home", title: "Manage Home", symbol: "slider.horizontal.3") { [menu] in
            menu.performed.append("manage-home")
        }]
        connection.indicator = ShellConnectionIndicator(health: .online, title: "Connected")
        shell.menu = menu
        shell.connection = connection
        shell.playback = player

        draw(shell)
        XCTAssertTrue(ShellHeader.isDrawn(over: shell.view))
        XCTAssertEqual(menu.views.last, shell.view)

        shell.select(.libraries)
        XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        draw(shell)
        XCTAssertFalse(ShellHeader.isDrawn(over: shell.view, detailDrawsChrome: true), "A detail page draws its own Back")
        XCTAssertTrue(ShellHeader.isDrawn(over: shell.view, detailDrawsChrome: false),
                      "Without detail services the page is unavailable and the shell keeps its Back")
        XCTAssertEqual(menu.views.last, shell.view)
        shell.back(.explicit)

        XCTAssertTrue(shell.open(.collectionMembers(collection: "6e617669-0000-4000-8000-00000000c001"), under: .collections,
                                 title: "Favourites"))
        draw(shell)
        XCTAssertTrue(ShellHeader.isDrawn(over: shell.view))
        XCTAssertEqual(menu.views.last, shell.view)

        player.nowPlaying = ShellNowPlaying(title: "Arrival", subtitle: "2016", isPlaying: true, progress: 1.4)
        XCTAssertEqual(player.nowPlaying?.progress, 1, "Progress is clamped to the bar")
        XCTAssertNotNil(shell.playStarted())
        draw(shell)
        XCTAssertEqual(menu.views.last, shell.view)

        XCTAssertTrue(shell.escapeBack())
        XCTAssertEqual(player.stopped.count, 1)
        XCTAssertNil(shell.view.playback)
        XCTAssertTrue(shell.escapeBack())
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertEqual(shell.view.destination, .libraries)
        XCTAssertTrue(shell.escapeBack(), "System Back at a non-Home root returns Home")
        XCTAssertEqual(shell.view.destination, .home)
        XCTAssertFalse(shell.escapeBack(), "At Home the escape gesture does nothing")
        draw(shell)

        menu.actions.first?.perform()
        XCTAssertEqual(menu.performed, ["manage-home"])
    }

    @MainActor
    func testAllDestinationsFitBelowTheCollectionAtTheLargestTypeSize() {
        let bar = DestinationBar(selected: .collections, serverCalls: 4, select: { _ in })
            .environment(\.dynamicTypeSize, .accessibility5)
        let host = UIHostingController(rootView: bar)
        let size = host.sizeThatFits(in: CGSize(width: 320, height: 200))
        XCTAssertEqual(size.width, 320, accuracy: 1)
        XCTAssertGreaterThanOrEqual(size.height, 48)
    }

    /// Draws the whole shell once off screen, as the app's root presents it.
    @MainActor
    private func draw(_ shell: PhoneShellModel) {
        let renderer = ImageRenderer(content: PhoneShellView(model: shell)
            .environment(shell)
            .frame(width: 390, height: 844))
        _ = renderer.uiImage
    }
}
