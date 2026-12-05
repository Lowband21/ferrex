import XCTest
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

final class SessionLifecycleCorpusTests: XCTestCase {
    /// Every view the shared connection lifecycle publishes in the canonical
    /// corpus (`fixtures/presentation/connection-lifecycle`) reaches its session
    /// screen with Rust's copy: failure views become recovery screens with the
    /// lifecycle's status and every action in order; signed-out and expired
    /// views become sign-in with the lifecycle's notice and actions.
    @MainActor
    func testEveryCorpusLifecycleViewReachesItsScreenWithRustCopy() throws {
        let traces = try PresentationCorpus.fixtures("connection-lifecycle").filter { $0.json["kind"] as? String == "trace" }
        XCTAssertFalse(traces.isEmpty, "The corpus has connection-lifecycle traces")
        var recoveries = 0
        var signIns = 0
        for trace in traces {
            guard let steps = try field(trace.json, "steps") as? [Any] else {
                throw FixtureError.invalid("\(trace.name): a trace needs steps")
            }
            for (index, value) in steps.enumerated() {
                let step: ConnectionLifecycleStep = try decode(value)
                guard let view = step.view else { continue }
                let label = "\(trace.name) step \(index)"
                switch view.state {
                case .unavailable(let server, _, let cached, let cause, _, let retry):
                    assertRecovery(.unavailable(server: server, cause: cause, cachedContent: cached, retryAtUS: retry),
                                   view, label)
                    recoveries += 1
                case .accessRejected(let server, let refusal):
                    assertRecovery(.accessRejected(server: server, refusal: refusal), view, label)
                    recoveries += 1
                case .clockMismatch(let server):
                    assertRecovery(.clockMismatch(server: server), view, label)
                    recoveries += 1
                case .signedOut(let server, let reason):
                    assertSignIn(.signedOut(server: server, reason: reason), server: server, view: view,
                                 notice: reason == .noSession ? nil : view.status.detail, label)
                    signIns += 1
                case .loginExpired(let server):
                    assertSignIn(.expired(server: server), server: server, view: view, notice: view.status.detail, label)
                    signIns += 1
                default:
                    continue
                }
            }
        }
        XCTAssertGreaterThan(recoveries, 0, "The corpus publishes failure views")
        XCTAssertGreaterThan(signIns, 0, "The corpus publishes sign-in views")
    }

    @MainActor
    private func assertRecovery(_ failure: NativeSessionFailure, _ view: ConnectionView, _ label: String,
                                file: StaticString = #filePath, line: UInt = #line) {
        let runtime = FakeSessionRuntime(state: .failed(failure), view: view)
        let model = SessionModel(runtime: runtime)
        XCTAssertEqual(model.route, .recovery(failure), label, file: file, line: line)
        let recovery = model.recovery(for: failure)
        XCTAssertEqual(recovery.title, view.status.short, label, file: file, line: line)
        XCTAssertEqual(recovery.detail, view.status.detail, label, file: file, line: line)
        XCTAssertEqual(recovery.actions, view.actions.map { SessionRecoveryAction.lifecycle($0) }, label,
                       file: file, line: line)
        for action in recovery.actions {
            XCTAssertFalse(action.label.isEmpty, label, file: file, line: line)
            XCTAssertFalse(action.symbol.isEmpty, label, file: file, line: line)
        }
    }

    @MainActor
    private func assertSignIn(_ state: NativeSessionState, server: ServerKey, view: ConnectionView, notice: String?,
                              _ label: String, file: StaticString = #filePath, line: UInt = #line) {
        let runtime = FakeSessionRuntime(state: state, view: view)
        let model = SessionModel(runtime: runtime)
        XCTAssertEqual(model.route, .signIn(server: server), label, file: file, line: line)
        XCTAssertEqual(model.signInNotice, notice, label, file: file, line: line)
        XCTAssertEqual(model.signInActions, view.actions.map { SessionRecoveryAction.lifecycle($0) }, label,
                       file: file, line: line)
    }
}
