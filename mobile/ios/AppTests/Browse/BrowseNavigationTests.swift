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
}
