import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

final class PhoneShellTests: XCTestCase {
    /// The shell starts unbound at Home and steps every destination through
    /// `NavigationHandle(form: .phone)`, rendering each through its slice route.
    @MainActor
    func testEveryPhoneDestinationIsSelectedThroughRust() {
        let shell = PhoneShellModel(clock: FixedClock())
        XCTAssertEqual(shell.view.destination, .home)
        XCTAssertEqual(shell.view.top.surface, .root)
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertEqual(shell.effects, [])
        XCTAssertEqual(Set(NavDestination.phoneOrder).count, 6, "The bar shows each destination once")
        let routes: [NavDestination: ShellRoute] = [
            .home: .browse(.home), .libraries: .browse(.libraries), .search: .browse(.search),
            .collections: .unavailable(.collections), .channels: .unavailable(.channels), .account: .account,
        ]
        var revision = shell.revision
        for destination in NavDestination.phoneOrder.reversed() {
            shell.select(destination)
            XCTAssertEqual(shell.view.destination, destination)
            XCTAssertEqual(shell.view.depth, 1)
            XCTAssertEqual(ShellRoute(shell.view), routes[destination])
            // Android phone Back policy (D14): a non-Home root goes Home; Home exits,
            // which iOS ignores; an on-screen Back stays on a root.
            XCTAssertEqual(shell.view.systemBack, destination == .home ? .exitApp : .returnHome)
            XCTAssertEqual(shell.view.explicitBack, .stayOnSurface)
            XCTAssertGreaterThan(shell.revision, revision)
            revision = shell.revision
        }
    }

    /// Every phone navigation trace in the canonical corpus replays through the
    /// real handle, so shell adapters can be checked against the same steps.
    func testPhoneNavigationCorpusReplaysThroughTheRealHandle() throws {
        let traces = try PresentationCorpus.fixtures("navigation").filter {
            $0.json["kind"] as? String == "trace" && $0.json["form"] as? String == "phone"
        }
        XCTAssertFalse(traces.isEmpty, "The corpus has phone navigation traces")
        for trace in traces {
            let handle = NavigationHandle(form: .phone)
            try replayTrace(trace, step: handle.step)
        }
    }
}
