import XCTest
import FerrexPresentationCore
@testable import FerrexClient

final class BrowseNavigationTests: XCTestCase {
    /// A Browse root opens a detail page through the shell's handle, a late open
    /// from the root's old token is dropped, and Back returns to the root.
    @MainActor
    func testBrowseRootOpensDetailAndBackReturnsToIt() {
        let shell = PhoneShellModel(clock: FixedClock())
        shell.select(.libraries)
        let root = shell.view.caller
        let movie = ItemKey(kind: .movie, media: "6e617669-0000-4000-8000-000000000001", series: nil, library: nil)
        shell.open(.detail(item: movie))
        XCTAssertEqual(ShellRoute(shell.view), .detail(movie))
        XCTAssertEqual(shell.view.destination, .libraries)
        XCTAssertEqual(shell.view.depth, 2)
        XCTAssertEqual(shell.view.below?.surface, .root)
        XCTAssertEqual(shell.view.explicitBack, .popFrame)

        let late = ItemKey(kind: .movie, media: "6e617669-0000-4000-8000-000000000002", series: nil, library: nil)
        shell.open(.detail(item: late), caller: root)
        XCTAssertEqual(ShellRoute(shell.view), .detail(movie))

        shell.back(.explicit)
        XCTAssertEqual(ShellRoute(shell.view), .browse(.libraries))
        XCTAssertEqual(shell.view.depth, 1)
    }

    /// A card's typed route reaches the shell as the shared `ItemKey`, with the
    /// caller captured when the user acted and the viewport it left, which the
    /// grid takes back once on Back.
    @MainActor
    func testTheNavigatorHandsTheTypedRouteToTheShell() {
        let shell = PhoneShellModel(clock: FixedClock())
        shell.select(.libraries)
        let grid = shell.view.top.id
        let navigator = PhoneShellBrowseNavigator(shell: shell)
        let caller = navigator.caller
        let route = BrowseDetailRoute(kind: .movie, media: BrowseFixture.id(4), library: BrowseFixture.movies.id)
        let leaving = ViewportAnchor(item: "movie:card-4", index: 3, offset: 0)
        navigator.openDetail(route, title: "Heat", caller: caller, leaving: leaving)
        XCTAssertEqual(ShellRoute(shell.view), .detail(route.item))
        XCTAssertEqual(shell.view.top.surface, .detail(item: ItemKey(
            kind: .movie, media: "6e617669-0000-4000-8000-000000000004", series: nil,
            library: "6e617669-0000-4000-8000-000000000901")))

        let later = BrowseDetailRoute(kind: .movie, media: BrowseFixture.id(5), library: BrowseFixture.movies.id)
        navigator.openDetail(later, title: nil, caller: caller, leaving: nil)
        XCTAssertEqual(ShellRoute(shell.view), .detail(route.item), "A late open from the grid's old token is dropped")
        shell.back(.explicit)
        XCTAssertEqual(ShellRoute(shell.view), .browse(.libraries))
        XCTAssertEqual(shell.view.top.id, grid)
        XCTAssertEqual(shell.takeAnchor(for: grid), leaving, "Back returns the grid's leaving viewport once")
        XCTAssertNil(shell.takeAnchor(for: grid))
    }

    @MainActor
    func testSeriesCanOpenFollowingWithoutPlayingOrRetargetingANewerVisit() {
        let shell = PhoneShellModel(clock: FixedClock())
        shell.select(.libraries)
        let navigator = PhoneShellBrowseNavigator(shell: shell)
        let guide = ChannelGuideMemory()
        let route = BrowseDetailRoute(kind: .series, media: BrowseFixture.id(37), library: BrowseFixture.shows.id)
        navigator.openDetail(route, title: nil, caller: navigator.caller, leaving: nil)
        let original = navigator.caller
        shell.back(.explicit)
        navigator.openDetail(route, title: nil, caller: navigator.caller, leaving: nil)
        navigator.openChannel(BrowseFixture.id(43).value, guide: guide, caller: original, leaving: nil)
        XCTAssertNil(guide.selectedID)
        XCTAssertEqual(shell.view.top.surface, .detail(item: route.item))
        let channel = BrowseFixture.id(51).value
        navigator.openChannel(channel, guide: guide, caller: navigator.caller, leaving: nil)
        XCTAssertEqual(shell.view.destination, .channels)
        XCTAssertEqual(guide.selectedID, channel)
        XCTAssertEqual(guide.revision, 1)
        XCTAssertNil(shell.view.playback)
    }

    /// See all opens the real collection under Collections; Back returns home.
    @MainActor
    func testSeeAllOpensTheCollectionUnderCollections() {
        let shell = PhoneShellModel(clock: FixedClock())
        let navigator = PhoneShellBrowseNavigator(shell: shell)
        let collection = BrowseFixture.id(77)
        navigator.openCollection(collection, title: "Because you watched Heat", caller: navigator.caller, leaving: nil)
        XCTAssertEqual(shell.view.top.surface, .collectionMembers(collection: collection.value))
        XCTAssertEqual(shell.view.destination, .collections)
        shell.back(.explicit)
        XCTAssertEqual(shell.view.destination, .home)
        XCTAssertEqual(shell.view.top.surface, .root)
    }

    func testBrowseIDsAreAdmittedOnlyInCanonicalForm() {
        XCTAssertEqual(BrowseID("6E617669-0000-4000-8000-00000000000A")?.value, "6e617669-0000-4000-8000-00000000000a")
        XCTAssertNil(BrowseID("lib-movies"))
        XCTAssertNil(BrowseID(""))
    }
}
