import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// Whether this process may start the live session owner.
///
/// FerrexApp also hosts FerrexClientTests, and it launches and renders its root
/// during every test run. While it hosts tests nothing live may start: no
/// network, Keychain, audio session or Rust connection. The decision reads only
/// the launch environment Xcode's test runner gives a test host, which is fixed
/// before the first view renders, so the gate and the tests see the same answer.
public enum SessionLaunchMode: Equatable, Sendable {
    /// A user launch: the gate starts the product session owner.
    case live
    /// FerrexApp is hosting XCTest: the gate gets an inert runtime.
    case hostingTests

    /// This process's mode, decided once from its launch environment.
    public static let current = detect(environment: ProcessInfo.processInfo.environment)

    /// Variables the test runner sets in a test host's launch environment.
    static let testHostVariables = [
        "XCTestConfigurationFilePath", "XCTestBundlePath", "XCTestSessionIdentifier", "XCInjectBundleInto",
    ]

    /// Any test-runner variable, or XCTest's injected bundle loader, marks a test host.
    static func detect(environment: [String: String]) -> SessionLaunchMode {
        let named = testHostVariables.contains { !(environment[$0] ?? "").isEmpty }
        let injected = (environment["DYLD_INSERT_LIBRARIES"] ?? "").contains("XCTest")
        return named || injected ? .hostingTests : .live
    }

    /// The runtime the gate owns in this mode: the product owner for a user
    /// launch, an inert one while hosting tests. The product owner is built
    /// here and started only by `SessionModel.start()`.
    @MainActor
    func makeRuntime() -> any SessionRuntime {
        switch self {
        case .live: return LiveSessionRuntime.product()
        case .hostingTests: return InertSessionRuntime()
        }
    }
}

/// The runtime while FerrexApp hosts tests: no server is known and every
/// command is refused without touching the network, the Keychain or Rust.
@MainActor
final class InertSessionRuntime: SessionRuntime {
    let state: NativeSessionState = .noServer(nil)
    let view: ConnectionView? = nil
    var onChange: (@MainActor () -> Void)?
    var onHostRequest: (@MainActor (NativeHostRequest) -> Void)?
    var deviceSignIn: (any SessionDeviceSignIn)? { nil }

    func start() {}
    func stop() {}
    func connect(input: String) async throws { throw SessionConnectionProblem.notCurrent }
    func reconnect() async throws { throw SessionConnectionProblem.notCurrent }
    func login(username: String, password: String) async throws { throw SessionSignInProblem.notCurrent }
    func rememberDevice(password: String) async throws { throw SessionSignInProblem.notCurrent }
    func logout() async throws { throw SessionSignOutProblem.notCurrent }
    func perform(_ action: ConnectionActionKind) {}
    func cancelServerChoice() {}
    func send(_ request: NativeRequest) async throws -> NativeResponse { throw NativeRequestError.notReady }
    func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket {
        throw NativeRequestError.notReady
    }
}
