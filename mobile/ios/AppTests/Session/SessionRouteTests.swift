import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class SessionRouteTests: XCTestCase {
    private typealias F = SessionFixtures

    /// Every typed session state picks its surface, as Android's `routeOf`
    /// does: Server for no server or a failed address, Loading while checking,
    /// Sign in for signed-out and expired sessions, Recovery for the rest.
    func testEveryStateRoutesToItsSurface() {
        let server = F.server
        let cases: [(NativeSessionState, SessionRoute)] = [
            (.noServer(nil), .connect(cancellable: false)),
            (.noServer(.firstRun), .connect(cancellable: false)),
            (.noServer(.resetConnection), .connect(cancellable: false)),
            (.failed(.connection(.invalidAddress)), .connect(cancellable: false)),
            (.failed(.connection(.noDirectRoute)), .connect(cancellable: false)),
            (.idle(server: server), .loading),
            (.connecting(server: nil), .loading),
            (.connecting(server: server), .loading),
            (.signedOut(server: server, reason: .noSession), .signIn(server: server)),
            (.signedOut(server: server, reason: .signedOut), .signIn(server: server)),
            (.signedOut(server: server, reason: .changedServer), .signIn(server: server)),
            (.authenticating(server: server), .signIn(server: server)),
            (.expired(server: server), .signIn(server: server)),
            (.ready(F.identity()), .content),
            (.failed(.networkUnavailable), .recovery(.networkUnavailable)),
            (.failed(.localNetworkDenied), .recovery(.localNetworkDenied)),
            (.failed(.proxyChanged), .recovery(.proxyChanged)),
            (.failed(.backgrounded), .recovery(.backgrounded)),
            (.failed(.secureStorageUnavailable), .recovery(.secureStorageUnavailable)),
            (.failed(.unavailable(server: server, cause: .unreachable, cachedContent: false, retryAtUS: 5)),
             .recovery(.unavailable(server: server, cause: .unreachable, cachedContent: false, retryAtUS: 5))),
            (.failed(.accessRejected(server: server, refusal: .forbidden)),
             .recovery(.accessRejected(server: server, refusal: .forbidden))),
            (.failed(.clockMismatch(server: server)), .recovery(.clockMismatch(server: server))),
        ]
        for (state, expected) in cases {
            XCTAssertEqual(SessionRouting.route(state: state, content: nil, choosingServer: false, activity: .idle),
                           expected, "\(state)")
        }
    }

    /// An open server choice covers every state and can be cancelled; a
    /// command in flight keeps its own screen while the owner passes through
    /// `.connecting` (connect) or reconnects first (sign-in after sign-out).
    func testServerChoiceAndCommandsInFlightKeepTheirScreens() {
        let identity = F.identity()
        XCTAssertEqual(SessionRouting.route(state: .ready(identity), content: identity, choosingServer: true,
                                            activity: .idle), .connect(cancellable: true))
        XCTAssertEqual(SessionRouting.route(state: .connecting(server: nil), content: nil, choosingServer: false,
                                            activity: .connecting), .connect(cancellable: false))
        XCTAssertEqual(SessionRouting.route(state: .connecting(server: nil), content: identity, choosingServer: true,
                                            activity: .connecting), .connect(cancellable: true))
        XCTAssertEqual(SessionRouting.route(state: .connecting(server: nil), content: nil, choosingServer: false,
                                            activity: .signingIn(server: F.server)), .signIn(server: F.server))
        XCTAssertEqual(SessionRouting.route(state: .failed(.connection(.unreachable)), content: nil,
                                            choosingServer: false, activity: .signingIn(server: F.server)),
                       .signIn(server: F.server))
    }

    /// Content stays mounted through the same session's transient states (iOS
    /// retires and reconnects on every resign-active and path change) and goes
    /// when another server shows up, the session ends or the grant lapses.
    func testContentCarriesOnlyThroughTheSameSessionsTransientStates() {
        let identity = F.identity()
        let renewed = F.identity(policy: 2)
        let kept: [NativeSessionState] = [
            .connecting(server: nil), .connecting(server: F.server), .idle(server: F.server),
            .failed(.backgrounded), .failed(.networkUnavailable),
            .failed(.unavailable(server: F.server, cause: .unreachable, cachedContent: true, retryAtUS: nil)),
        ]
        for state in kept {
            XCTAssertEqual(SessionRouting.carriedContent(identity, into: state), identity, "\(state)")
            XCTAssertEqual(SessionRouting.route(state: state, content: identity, choosingServer: false, activity: .idle),
                           .content, "\(state)")
        }
        XCTAssertEqual(SessionRouting.carriedContent(identity, into: .ready(renewed)), renewed)
        XCTAssertEqual(SessionRouting.carriedContent(nil, into: .ready(identity)), identity)
        let dropped: [NativeSessionState] = [
            .noServer(nil), .noServer(.resetConnection), .connecting(server: F.otherServer), .idle(server: F.otherServer),
            .signedOut(server: F.server, reason: .signedOut), .authenticating(server: F.server), .expired(server: F.server),
            .failed(.connection(.unreachable)), .failed(.localNetworkDenied), .failed(.proxyChanged),
            .failed(.secureStorageUnavailable),
            .failed(.unavailable(server: F.server, cause: .unreachable, cachedContent: false, retryAtUS: nil)),
            .failed(.unavailable(server: F.otherServer, cause: .unreachable, cachedContent: true, retryAtUS: nil)),
            .failed(.accessRejected(server: F.server, refusal: .refused)), .failed(.clockMismatch(server: F.server)),
        ]
        for state in dropped {
            XCTAssertNil(SessionRouting.carriedContent(identity, into: state), "\(state)")
        }
        XCTAssertNil(SessionRouting.carriedContent(nil, into: .connecting(server: nil)))
        XCTAssertEqual(SessionContentKey(identity), SessionContentKey(renewed), "an access renewal keeps the content")
        XCTAssertNotEqual(SessionContentKey(identity), SessionContentKey(F.identity(account: "bob")))
    }

    /// The line over carried content names the transient state, in the
    /// lifecycle's copy when it published one.
    func testContentStatusNamesTransientStates() {
        let outage = NativeSessionState.failed(.unavailable(server: F.server, cause: .unreachable, cachedContent: true,
                                                            retryAtUS: nil))
        let view = F.view(.unavailable(server: F.server, authority: nil, cached: true, cause: .unreachable,
                                       checking: false, nextRetryAtUs: nil), short: "Server unreachable")
        XCTAssertEqual(SessionRouting.contentStatus(state: outage, view: view), "Server unreachable")
        XCTAssertEqual(SessionRouting.contentStatus(state: outage, view: nil), "Server unavailable")
        XCTAssertEqual(SessionRouting.contentStatus(state: .connecting(server: nil), view: nil), "Reconnecting…")
        XCTAssertEqual(SessionRouting.contentStatus(state: .idle(server: F.server), view: nil), "Reconnecting…")
        XCTAssertEqual(SessionRouting.contentStatus(state: .failed(.networkUnavailable), view: nil), "Offline")
        XCTAssertNil(SessionRouting.contentStatus(state: .ready(F.identity()), view: nil))
        XCTAssertNil(SessionRouting.contentStatus(state: .failed(.backgrounded), view: nil))
    }
}
