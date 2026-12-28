import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class SessionRecoveryTests: XCTestCase {
    private typealias F = SessionFixtures

    /// Sign-in refusals read as Android's password login does (and as the
    /// server's `map_auth_error` means them); other thrown errors are typed.
    func testSignInErrorsMapToTypedProblemsWithCopy() {
        let refusals: [(Int, String)] = [
            (401, "The username or password was not accepted."),
            (428, "Enter your authenticator or recovery code."),
            (403, "This device is not eligible for authentication on that server."),
            (404, "That account is not available on this server."),
            (429, "Too many sign-in attempts. Wait a moment, then try again."),
            (500, "Sign in failed."),
        ]
        for (status, copy) in refusals {
            let problem = SessionSignInProblem(NativeSignInFailure.refused(status: status))
            XCTAssertEqual(problem, .refused(status: status))
            XCTAssertEqual(problem.message, copy)
        }
        XCTAssertEqual(SessionSignInProblem(NativeSignInFailure.unreachable), .unreachable)
        XCTAssertEqual(SessionSignInProblem(NativeSignInFailure.invalidResponse), .invalidResponse)
        XCTAssertEqual(SessionSignInProblem(NativeSignInFailure.accountMismatch), .accountMismatch)
        XCTAssertEqual(SessionSignInProblem(NativeSessionFailure.connection(.unreachable)), .connection(.unreachable))
        XCTAssertEqual(SessionSignInProblem(NativeSessionFailure.secureStorageUnavailable), .secureStorageUnavailable)
        XCTAssertEqual(SessionSignInProblem(NativeSessionFailure.proxyChanged), .notCurrent)
        XCTAssertEqual(SessionSignInProblem(signInError: SessionSignInProblem.refused(status: 429)), .refused(status: 429))
        XCTAssertEqual(SessionSignInProblem(signInError: CancellationError()), .notCurrent)
        XCTAssertEqual(SessionSignOutProblem(signOutError: SessionSignOutProblem.secureStorageUnavailable),
                       .secureStorageUnavailable)
        XCTAssertEqual(SessionSignOutProblem(signOutError: CancellationError()), .notCurrent)
        XCTAssertEqual(SessionSignOutProblem(signOutError: URLError(.timedOut)), .serverUnconfirmed)
        let problems: [SessionSignInProblem] = [.missingCredentials, .unreachable, .invalidResponse, .accountMismatch,
                                                 .connection(.noDirectRoute), .secureStorageUnavailable, .notCurrent]
        XCTAssertEqual(Set(problems.map(\.message)).count, problems.count)
    }

    /// Native failures have no lifecycle view, so they get local copy and only
    /// the native actions that help; none offers an action that cannot work.
    func testNativeFailuresGetLocalCopyAndNativeActions() {
        let expected: [(NativeSessionFailure, [SessionRecoveryAction])] = [
            (.networkUnavailable, []), (.backgrounded, []), (.secureStorageUnavailable, []),
            (.localNetworkDenied, [.openSettings]), (.proxyChanged, [.reconnect]),
            (.connection(.noDirectRoute), [.reconnect, .changeServer]),
            (.unavailable(server: F.server, cause: .unreachable, cachedContent: false, retryAtUS: nil), [.reconnect]),
            (.accessRejected(server: F.server, refusal: .forbidden), [.reconnect]),
            (.clockMismatch(server: F.server), [.reconnect]),
        ]
        var titles = Set<String>()
        for (failure, actions) in expected {
            let recovery = SessionRecovery(failure: failure, view: nil)
            XCTAssertEqual(recovery.actions, actions, "\(failure)")
            XCTAssertFalse(recovery.title.isEmpty)
            XCTAssertFalse(recovery.detail.isEmpty)
            titles.insert(recovery.title)
        }
        XCTAssertEqual(titles.count, expected.count, "each failure has its own title")
        XCTAssertEqual(SessionRecovery(failure: .connection(.noDirectRoute), view: nil).detail,
                       SessionConnectionProblem.message(for: .noDirectRoute))
    }

    /// A failure the lifecycle published shows its status copy and every
    /// recovery action in its order, with Rust's availability and reasons.
    func testLifecycleFailuresShowTheLifecyclesCopyAndActions() {
        let actions = [F.action(.retry, label: "Retry"), F.action(.changeServer, label: "Change server", enabled: false),
                       F.action(.signOut, label: "Sign out"), F.action(.resetConnection, label: "Reset connection")]
        let view = F.view(.accessRejected(server: F.server, refusal: .forbidden), short: "Access refused",
                          detail: "Your account cannot open this server's libraries.", actions: actions)
        let recovery = SessionRecovery(failure: .accessRejected(server: F.server, refusal: .forbidden), view: view)
        XCTAssertEqual(recovery.title, "Access refused")
        XCTAssertEqual(recovery.detail, "Your account cannot open this server's libraries.")
        XCTAssertEqual(recovery.actions, actions.map { SessionRecoveryAction.lifecycle($0) })
        XCTAssertEqual(recovery.actions.map(\.label), ["Retry", "Change server", "Sign out", "Reset connection"])
        XCTAssertEqual(recovery.actions.map(\.disabledReason), [nil, "Busy now", nil, nil])
        XCTAssertEqual(recovery.actions.map(\.isDestructive), [false, false, true, true])
        XCTAssertEqual(recovery.actions.map(\.hint), ["Retry detail", "Change server detail", "Sign out detail",
                                                      "Reset connection detail"])
        // A native failure ignores a lifecycle view it does not come from.
        XCTAssertEqual(SessionRecovery(failure: .proxyChanged, view: view).actions, [.reconnect])
    }

    /// Every recovery action kind has its own symbol.
    func testEveryActionKindHasASymbol() {
        let kinds: [ConnectionActionKind] = [.retry, .signOut, .changeServer, .resetConnection, .diagnostics,
                                             .clearCache, .quit]
        let symbols = kinds.map(SessionRecoveryAction.symbol(for:))
        XCTAssertFalse(symbols.contains { $0.isEmpty })
        XCTAssertEqual(Set(symbols).count, kinds.count)
        XCTAssertEqual(SessionRecoveryAction.reconnect.symbol, "arrow.clockwise")
        XCTAssertEqual(SessionRecoveryAction.openSettings.label, "Open Settings")
    }
}
