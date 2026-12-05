import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

final class ShellBackTests: XCTestCase {
    /// SHELL-03 on iOS: the leading-edge swipe is system Back and the header's
    /// Back is explicit Back, both decided by Rust's `back_action`. At Home the
    /// swipe is off, and a system Back that reaches Rust exits on Android and does
    /// nothing here.
    @MainActor
    func testEdgeSwipeAndHeaderBackFollowTheSharedPolicy() {
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        XCTAssertEqual(shell.backAction(.system), .exitApp)
        XCTAssertNil(ShellBackAffordance.edgeSwipe(shell.backAction(.system)))
        XCTAssertFalse(ShellBackAffordance.showsBackButton(shell.backAction(.explicit)))
        let home = shell.view
        shell.back(.system)
        XCTAssertEqual(shell.effects, [.exitApp])
        XCTAssertEqual(shell.view, home, "ExitApp is a no-op on iOS")

        shell.select(.search)
        XCTAssertEqual(ShellBackAffordance.edgeSwipe(shell.backAction(.system)), .returnHome)
        XCTAssertFalse(ShellBackAffordance.showsBackButton(shell.backAction(.explicit)))
        shell.back(.system)
        XCTAssertEqual(shell.view.destination, .home)

        shell.select(.libraries)
        XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        XCTAssertEqual(ShellBackAffordance.edgeSwipe(shell.backAction(.system)), .popFrame)
        XCTAssertTrue(ShellBackAffordance.showsBackButton(shell.backAction(.explicit)))
        XCTAssertEqual(shell.backAction(.system), shell.view.systemBack)
        XCTAssertEqual(shell.backAction(.explicit), shell.view.explicitBack)
        let diagnostics = BackContext(diagnostics: true, recovery: false)
        XCTAssertEqual(shell.backAction(.system, context: diagnostics), .closeDiagnostics)
        let recovery = BackContext(diagnostics: false, recovery: true)
        XCTAssertNil(ShellBackAffordance.edgeSwipe(shell.backAction(.system, context: recovery)),
                     "On a recovery surface the phone exits, which iOS does not")
        shell.back(.explicit)
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertEqual(shell.view.destination, .libraries)
    }

    /// The leading-edge strip is armed only over a layer the shell owns, so a
    /// root that runs its own stack (Account's settings pages) keeps iOS's native
    /// back swipe; Return Home at a root stays on the escape gesture.
    @MainActor
    func testEdgeStripArmsOnlyOverLayersTheShellOwns() throws {
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        shell.playback = ShellFakePlayback()
        XCTAssertFalse(ShellBackAffordance.armsEdgeStrip(shell.backAction(.system)), "Home")
        shell.select(.account)
        XCTAssertEqual(shell.backAction(.system), .returnHome)
        XCTAssertFalse(ShellBackAffordance.armsEdgeStrip(shell.backAction(.system)), "The Account root")
        XCTAssertTrue(shell.escapeBack(), "The escape gesture still returns Home")
        XCTAssertEqual(shell.view.destination, .home)

        shell.select(.libraries)
        XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        XCTAssertTrue(ShellBackAffordance.armsEdgeStrip(shell.backAction(.system)), "A frame above its root")
        XCTAssertNotNil(shell.playStarted())
        XCTAssertTrue(ShellBackAffordance.armsEdgeStrip(shell.backAction(.system)), "Playback")
        let diagnostics = BackContext(diagnostics: true, recovery: false)
        XCTAssertTrue(ShellBackAffordance.armsEdgeStrip(shell.backAction(.system, context: diagnostics)), "Diagnostics")
    }

    /// Back from playback stops the player slot and returns to the frame where
    /// Play was pressed; the player's synchronous end is stepped after the
    /// running effects, and Rust drops it because the layer already closed.
    @MainActor
    func testBackFromPlaybackStopsThePlayerAndReturnsToItsCaller() throws {
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let player = ShellFakePlayback()
        shell.playback = player
        shell.select(.libraries)
        XCTAssertTrue(shell.open(.detail(item: ShellFixtures.movieA)))
        let caller = shell.view.caller
        let layer = try XCTUnwrap(shell.playStarted())
        XCTAssertEqual(shell.view.playback, layer)
        XCTAssertFalse(shell.isCurrent(caller), "Actions wait while the layer is open")
        XCTAssertEqual(ShellBackAffordance.edgeSwipe(shell.backAction(.system)), .closePlayback)
        player.onStop = { [unowned shell] op in shell.playbackEnded(op) }

        shell.back(.system)
        XCTAssertEqual(player.stopped, [layer])
        XCTAssertNil(shell.view.playback)
        XCTAssertEqual(shell.view.caller, caller)
        XCTAssertEqual(shell.view.depth, 2)
        XCTAssertTrue(shell.isCurrent(caller))
        XCTAssertNil(shell.playStarted(caller: CallerToken(frame: caller.frame, visit: caller.visit + 100, epoch: caller.epoch)),
                     "A Play from a visit that is not on top opens nothing")
    }

    /// Keys that would trap when lifted into Rust are refused before the step, and
    /// a late open from a frame that is no longer on top opens nothing.
    @MainActor
    func testInvalidKeysAndLateOpensOpenNothing() {
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let revision = shell.revision
        XCTAssertFalse(shell.open(.detail(item: ItemKey(kind: .movie, media: "movie-1", series: nil, library: nil))))
        XCTAssertFalse(shell.open(.detail(item: ItemKey(kind: .movie, media: ShellFixtures.movieA.media, series: nil,
                                                         library: "library-1"))))
        XCTAssertFalse(shell.open(.collectionMembers(collection: "collection-1")))
        XCTAssertFalse(shell.seriesNavigate(ShellFixtures.series, selection: SeriesSelection(season: "season-1", episode: nil),
                                            action: .open))
        XCTAssertEqual(shell.revision, revision)

        let root = shell.view.caller
        XCTAssertTrue(shell.open(.collectionMembers(collection: "6e617669-0000-4000-8000-00000000c001"), under: .collections,
                                 title: "Favourites"))
        XCTAssertEqual(shell.view.destination, .collections)
        XCTAssertEqual(shell.title(of: shell.view.top), "Favourites")
        XCTAssertFalse(shell.open(.detail(item: ShellFixtures.movieA), caller: root))
        XCTAssertEqual(shell.view.depth, 2)
        shell.back(.explicit)
        XCTAssertEqual(shell.view.destination, .home, "Back from a collection opened at Home returns Home")
    }

    /// A series moves under the shared policy: changing its season keeps one series
    /// frame, and an anchor noted on the grid crosses with the open and comes back
    /// with Back.
    @MainActor
    func testSeriesNavigationAndAnchorsCrossOnlyWithDiscreteEvents() throws {
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        shell.select(.libraries)
        let grid = ViewportAnchor(item: "series:1", index: 40, offset: 12)
        shell.noteAnchor(grid, for: shell.view.caller)
        XCTAssertTrue(shell.open(.detail(item: ShellFixtures.series)))
        XCTAssertTrue(shell.seriesNavigate(ShellFixtures.series,
                                           selection: SeriesSelection(season: "6e617669-0000-4000-8000-0000000000a1", episode: nil),
                                           action: .open))
        XCTAssertEqual(shell.view.depth, 2)
        XCTAssertEqual(seriesSelection(frame: shell.view.top)?.season, "6e617669-0000-4000-8000-0000000000a1")
        XCTAssertTrue(shell.seriesNavigate(ShellFixtures.series,
                                           selection: SeriesSelection(season: "6e617669-0000-4000-8000-0000000000a2", episode: nil),
                                           action: .open))
        XCTAssertEqual(shell.view.depth, 2, "Changing the season keeps one series frame")
        XCTAssertEqual(seriesSelection(frame: shell.view.top)?.season, "6e617669-0000-4000-8000-0000000000a2")

        let restores = shell.restores
        shell.back(.explicit)
        XCTAssertEqual(shell.restores, restores + 1)
        XCTAssertEqual(shell.takeAnchor(for: shell.view.top.id), grid)
    }
}
