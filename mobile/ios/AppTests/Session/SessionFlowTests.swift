import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Session flows the slice review found broken: failures the owner publishes
/// by itself, a spent Change server, a lasting `.idle`, problems carried across
/// servers and Reset connection after a sign-out.
final class SessionFlowTests: XCTestCase {
    private typealias F = SessionFixtures

    /// A connection failure the owner publishes for a remembered server (a
    /// reconnect on launch) is a recovery with Reconnect and Change server;
    /// with no server remembered, the connection screen says why.
    @MainActor
    func testOwnerPublishedConnectionFailuresExplainThemselves() async {
        let runtime = FakeSessionRuntime(state: .idle(server: F.server))
        let model = SessionModel(runtime: runtime)
        model.start()
        runtime.publish(.failed(.connection(.noDirectRoute)))
        XCTAssertEqual(model.route, .recovery(.connection(.noDirectRoute)))
        XCTAssertEqual(model.currentServer, F.server)
        XCTAssertEqual(model.recovery(for: .connection(.noDirectRoute)).actions, [.reconnect, .changeServer])
        await model.run(.changeServer)
        XCTAssertEqual(model.serverChoice, SessionServerChoice(current: F.server))
        XCTAssertEqual(model.route, .connect(cancellable: true))

        let fresh = FakeSessionRuntime()
        let first = SessionModel(runtime: fresh)
        first.start()
        fresh.publish(.failed(.connection(.unreachable)))
        XCTAssertEqual(first.route, .connect(cancellable: false))
        XCTAssertEqual(first.connectionProblem, .connection(.unreachable))
    }

    /// A Change server whose connect failed has already cost the previous
    /// session: it is no longer cancellable, the problem shows, and the
    /// previous server is offered by its address.
    @MainActor
    func testAFailedChangeServerOffersTheWayBackInsteadOfCancel() async {
        let identity = F.identity()
        let runtime = FakeSessionRuntime(state: .ready(identity))
        let model = SessionModel(runtime: runtime)
        runtime.emit(.chooseServer(current: F.server))
        XCTAssertEqual(model.route, .connect(cancellable: true))
        model.serverDraft = F.otherServer
        runtime.connectStates = [.connecting(server: nil), .failed(.connection(.unreachable))]
        runtime.connectError = SessionConnectionProblem.connection(.unreachable)
        await model.connect()
        XCTAssertNil(model.serverChoice)
        XCTAssertEqual(model.route, .connect(cancellable: false))
        XCTAssertEqual(model.connectionProblem, .connection(.unreachable))
        XCTAssertEqual(model.returnAction, .returnToServer(F.server))
        XCTAssertEqual(model.returnAction?.label, "Return to ferrex.example")

        runtime.connectError = nil
        runtime.connectStates = [.connecting(server: F.server)]
        await model.returnToPreviousServer()
        XCTAssertEqual(runtime.calls.last, .connect(F.server))
        XCTAssertNil(model.connectionProblem)
        runtime.publish(.ready(identity))
        XCTAssertNil(model.returnAction)
    }

    /// The owner rests in `.idle` after an authority loss: the content goes
    /// once `.idle` outlasts the turn, while a redial's synchronous hop through
    /// it keeps the content.
    @MainActor
    func testALastingIdleEndsTheContent() async {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        let model = SessionModel(runtime: runtime)
        runtime.publish(.idle(server: F.server))
        runtime.publish(.connecting(server: nil))
        await settle { false }
        XCTAssertNotNil(model.content, "a redial's hop through idle keeps the content")

        runtime.publish(.ready(F.identity()))
        runtime.publish(.idle(server: F.server))
        XCTAssertNotNil(model.content)
        await settle { model.content == nil }
        XCTAssertNil(model.content)
        XCTAssertEqual(model.route, .loading)
        runtime.publish(.connecting(server: F.server))
        XCTAssertNil(model.content, "nothing carries until a session is verified again")
    }

    /// A refusal and the username typed for one server do not carry over to another.
    @MainActor
    func testSignInProblemsStayWithTheirServer() async {
        let runtime = FakeSessionRuntime(state: .signedOut(server: F.server, reason: .noSession))
        let model = SessionModel(runtime: runtime)
        model.start()
        model.usernameDraft = "alice"
        runtime.loginError = SessionSignInProblem.refused(status: 401)
        await model.signIn(password: "wrong")
        XCTAssertEqual(model.signInProblem, .refused(status: 401))
        runtime.publish(.signedOut(server: F.otherServer, reason: .changedServer))
        XCTAssertNil(model.signInProblem)
        XCTAssertEqual(model.usernameDraft, "")
    }

    /// After a sign-out ended the lifecycle, sign-in still offers Reset
    /// connection: it reconnects so Rust lists it, then takes Rust's own. The
    /// notice keeps saying the user signed out through that reconnect.
    @MainActor
    func testResetConnectionAfterASignOutReconnectsFirst() async {
        let runtime = FakeSessionRuntime(state: .ready(F.identity()))
        let model = SessionModel(runtime: runtime)
        runtime.logoutStates = [.signedOut(server: F.server, reason: .signedOut)]
        await model.signOut()
        runtime.publish(.signedOut(server: F.server, reason: .noSession))
        XCTAssertEqual(model.signInNotice, "You signed out of this server.")
        XCTAssertTrue(model.offersLocalReset)
        let signedOut = F.view(.signedOut(server: F.server, reason: .noSession),
                               actions: [F.action(.changeServer, label: "Change server"),
                                         F.action(.resetConnection, label: "Reset connection")])
        runtime.whileRunning = { runtime.publish(.signedOut(server: F.server, reason: .noSession), view: signedOut) }
        await model.run(.resetConnection)
        XCTAssertEqual(runtime.calls, [.logout, .reconnect, .perform(.resetConnection)])
        XCTAssertTrue(SessionRecoveryAction.resetConnection.isDestructive)
        XCTAssertEqual(SessionPendingFeature.serverSetupStatus.reportItems, [])
    }

    /// Lets main-actor work scheduled by the model run, up to a bound.
    @MainActor
    private func settle(until done: () -> Bool) async {
        for _ in 0..<100 where !done() {
            await Task.yield()
        }
    }
}
