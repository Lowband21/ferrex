import SwiftUI
import UIKit
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class SessionScreenTests: XCTestCase {
    private typealias F = SessionFixtures

    /// The connection screen's line and actions come from the lifecycle, as on
    /// Android: why no server is chosen, or what Change server does; every
    /// action but Change server, which the screen itself is.
    @MainActor
    func testConnectionScreenFollowsTheLifecyclesCopyAndActions() async {
        let runtime = FakeSessionRuntime()
        let model = SessionModel(runtime: runtime)
        XCTAssertEqual(model.serverPickerCopy, "Enter a server address or Ferrex connection link to start.")
        XCTAssertEqual(model.connectActions, [])
        runtime.publish(.noServer(.resetConnection), view: F.view(.noServer(reason: .resetConnection),
                                                                  detail: "Connect to a server to start."))
        XCTAssertEqual(model.serverPickerCopy, "Connect to a server to start.")
        let identity = F.identity()
        let actions = [F.action(.retry, label: "Retry"), F.action(.changeServer, label: "Change server"),
                       F.action(.resetConnection, label: "Reset connection")]
        runtime.publish(.ready(identity), view: F.view(.ready(authority: identity.authority, access: identity.access),
                                                       actions: actions))
        XCTAssertEqual(model.serverPickerCopy, "Change server detail")
        XCTAssertEqual(model.connectActions.map(\.label), ["Retry", "Reset connection"])
        XCTAssertNil(model.suggestedAddress)
        model.serverDraft = "http://ferrex.example"
        await model.connect()
        XCTAssertEqual(model.suggestedAddress, "https://ferrex.example")
        XCTAssertFalse(model.offersDeviceName)
    }

    /// Cancel while a code link is being looked up abandons it: nothing is
    /// sent, and the picker closes back to the session at once.
    @MainActor
    func testCancellingDuringALookupSendsNothing() async {
        let identity = F.identity()
        let runtime = FakeSessionRuntime(state: .ready(identity))
        let seen = SessionRouteRecorder()
        let model = SessionModel(runtime: runtime) { _ in
            seen.model?.cancelServerChoice()
            seen.routes.append(seen.model?.route ?? .loading)
            seen.flags.append(seen.model?.isBusy ?? true)
            return F.profile(endpoint: F.otherServer)
        }
        seen.model = model
        runtime.emit(.chooseServer(current: F.server))
        model.serverDraft = "https://directory.example/ferrex-connect/join/ABCDEFGHJK"
        await model.connect()
        XCTAssertEqual(seen.routes, [.content])
        XCTAssertEqual(seen.flags, [false])
        XCTAssertEqual(runtime.calls, [.cancelServerChoice])
        XCTAssertNil(model.connectionProblem)
        XCTAssertFalse(model.isBusy)
        XCTAssertEqual(model.route, .content)
    }

    /// Busy flags follow the command in flight, so screens disable the rest.
    @MainActor
    func testBusyFlagsFollowTheCommandInFlight() async {
        let runtime = FakeSessionRuntime(state: .signedOut(server: F.server, reason: .noSession))
        let model = SessionModel(runtime: runtime)
        let seen = SessionRouteRecorder()
        runtime.whileRunning = {
            seen.flags.append(model.isBusy)
            seen.flags.append(model.isConnecting)
            seen.flags.append(model.isSigningIn)
        }
        model.usernameDraft = "alice"
        await model.signIn(password: "secret")
        model.serverDraft = F.otherServer
        await model.connect()
        XCTAssertEqual(seen.flags, [true, false, true, true, true, false])
        XCTAssertFalse(model.isBusy)
    }

    /// The gate builds its model once, and in this test host over the inert runtime.
    @MainActor
    func testGateHolderBuildsOneInertModelInTheTestHost() {
        guard SessionLaunchMode.current == .hostingTests else {
            return XCTFail("FerrexApp must be hosting these tests")
        }
        let holder = SessionModelHolder()
        let model = holder.model
        XCTAssertTrue(holder.model === model)
        XCTAssertEqual(model.route, .connect(cancellable: false))
    }

    /// Every session screen lays out, with the lifecycle's actions where it has
    /// them, and signed-in content shows when nothing covers it.
    @MainActor
    func testEverySessionScreenLaysOut() {
        let identity = F.identity()
        let ready = F.view(.ready(authority: identity.authority, access: identity.access),
                           actions: [F.action(.changeServer, label: "Change server"),
                                     F.action(.signOut, label: "Sign out")])
        let screens: [(NativeSessionState, ConnectionView?, SessionRoute)] = [
            (.noServer(nil), nil, .connect(cancellable: false)),
            (.idle(server: F.server), nil, .loading),
            (.signedOut(server: F.directServer, reason: .signedOut), nil, .signIn(server: F.directServer)),
            (.expired(server: F.server),
             F.view(.loginExpired(server: F.server), actions: [F.action(.resetConnection, label: "Reset connection")]),
             .signIn(server: F.server)),
            (.failed(.localNetworkDenied), nil, .recovery(.localNetworkDenied)),
            (.failed(.accessRejected(server: F.server, refusal: .forbidden)),
             F.view(.accessRejected(server: F.server, refusal: .forbidden),
                    actions: [F.action(.retry, label: "Retry", enabled: false)]),
             .recovery(.accessRejected(server: F.server, refusal: .forbidden))),
            (.ready(identity), ready, .content),
        ]
        for (state, view, route) in screens {
            let model = SessionModel(runtime: FakeSessionRuntime(state: state, view: view))
            XCTAssertEqual(model.route, route, "\(state)")
            assertLaysOut(model, "\(state)")
        }
        let runtime = FakeSessionRuntime(state: .ready(identity), view: ready)
        let picker = SessionModel(runtime: runtime)
        runtime.emit(.chooseServer(current: F.server))
        XCTAssertEqual(picker.route, .connect(cancellable: true))
        assertLaysOut(picker, "picker over content")
    }

    @MainActor
    private func assertLaysOut(_ model: SessionModel, _ label: String, file: StaticString = #filePath,
                               line: UInt = #line) {
        let host = UIHostingController(rootView: SessionGateView(model: model) { Text("Signed-in content") })
        let screen = CGSize(width: 390, height: 844)
        let size = host.sizeThatFits(in: screen)
        XCTAssertGreaterThan(size.height, 0, label, file: file, line: line)
        host.view.frame = CGRect(origin: .zero, size: screen)
        host.view.layoutIfNeeded()
        XCTAssertEqual(host.view.bounds.size, screen, label, file: file, line: line)
    }
}
