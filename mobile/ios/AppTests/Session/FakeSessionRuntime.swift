import Foundation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// A scripted `SessionRuntime`: records every command, publishes the states a
/// test scripts for it, and throws what the test sets. Everything is
/// synchronous on the main actor, so tests are deterministic.
@MainActor
final class FakeSessionRuntime: SessionRuntime {
    enum Call: Equatable {
        case start, stop, connect(String), reconnect, login(String), rememberDevice, logout
        case perform(ConnectionActionKind), cancelServerChoice, send(String)
    }

    private(set) var state: NativeSessionState
    private(set) var view: ConnectionView?
    private(set) var restorations: UInt64 = 0
    var onChange: (@MainActor () -> Void)?
    var onHostRequest: (@MainActor (NativeHostRequest) -> Void)?
    var deviceSignIn: (any SessionDeviceSignIn)?
    var phone: (any SessionPhone)?
    private(set) var calls: [Call] = []
    /// The passwords `login` received, kept apart from `calls`.
    private(set) var passwords: [String] = []

    var startError: (any Error)?
    var connectError: (any Error)?
    var reconnectError: (any Error)?
    var loginError: (any Error)?
    var logoutError: (any Error)?
    /// States published, in order, while each command runs.
    var connectStates: [NativeSessionState] = []
    var loginStates: [NativeSessionState] = []
    var logoutStates: [NativeSessionState] = []
    /// Host requests emitted synchronously when `perform(kind)` runs.
    var hostRequests: [ConnectionActionKind: NativeHostRequest] = [:]
    /// Runs inside every async command, after its scripted states.
    var whileRunning: (@MainActor () -> Void)?
    var beforeReply: (@MainActor () throws -> Void)?
    var response = NativeResponse(status: 200)

    init(state: NativeSessionState = .noServer(nil), view: ConnectionView? = nil) {
        self.state = state
        self.view = view
    }

    func publish(_ state: NativeSessionState, view: ConnectionView? = nil) {
        self.state = state
        self.view = view
        onChange?()
    }

    /// The server is back in the session that is published already.
    func restore() {
        restorations &+= 1
        onChange?()
    }

    func emit(_ request: NativeHostRequest) { onHostRequest?(request) }

    func start() throws {
        calls.append(.start)
        if let startError { throw startError }
    }
    func stop() { calls.append(.stop) }
    func connect(input: String) async throws {
        calls.append(.connect(input))
        try run(connectStates, connectError)
    }
    func reconnect() async throws {
        calls.append(.reconnect)
        try run([], reconnectError)
    }
    func login(username: String, password: String) async throws {
        calls.append(.login(username))
        passwords.append(password)
        try run(loginStates, loginError)
    }
    func rememberDevice(password: String) async throws {
        calls.append(.rememberDevice)
        passwords.append(password)
        try run([], nil)
    }
    func logout() async throws {
        calls.append(.logout)
        try run(logoutStates, logoutError)
    }
    func perform(_ action: ConnectionActionKind) {
        calls.append(.perform(action))
        if let request = hostRequests[action] { emit(request) }
    }
    func cancelServerChoice() { calls.append(.cancelServerChoice) }
    func send(_ request: NativeRequest) async throws -> NativeResponse {
        calls.append(.send(request.path))
        try beforeReply?()
        return response
    }
    func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket {
        throw NativeRequestError.notReady
    }

    private func run(_ states: [NativeSessionState], _ error: (any Error)?) throws {
        for next in states { publish(next, view: view) }
        whileRunning?()
        if let error { throw error }
    }
}

/// Sign-in under a chosen device name.
@MainActor
final class FakeDeviceSignIn: SessionDeviceSignIn {
    let proposedDeviceName = "Living Room iPhone"
    private(set) var logins: [(username: String, deviceName: String)] = []

    var playerSignInURL: URL?
    func login(username: String, password: String, deviceName: String, code: NativeSignInCode?) async throws {
        logins.append((username, deviceName))
    }
}

/// Records what a model showed while a scripted command ran.
@MainActor
final class SessionRouteRecorder {
    var routes: [SessionRoute] = []
    var flags: [Bool] = []
    weak var model: SessionModel?
}

/// Records the states a hook heard.
@MainActor
final class SessionStateRecorder {
    var states: [NativeSessionState] = []
}

/// Values built from the generated FFI records, never decoded from strings.
enum SessionFixtures {
    static let server: ServerKey = "https://ferrex.example"
    static let otherServer: ServerKey = "https://other.example"
    static let directServer: ServerKey = "ferrex://server/00000000-0000-4000-8000-000000000001/" + String(repeating: "11", count: 32)

    static func identity(account: AccountKey = "alice", server: ServerKey = server, epoch: UInt64 = 1,
                         policy: Int64 = 1) -> NativeSessionIdentity {
        NativeSessionIdentity(
            authority: Authority(account: account, server: server, epoch: epoch, corpusRevision: 1),
            access: AccessSnapshot(accountId: account, serverId: "server-1", policyRevision: policy, corpusRevision: 1,
                                   permittedLibraryIds: ["library-1"], verifiedAt: "2026-12-05T00:00:00Z",
                                   expiresAt: "2026-12-05T01:00:00Z"),
            deviceID: UUID(uuidString: "00000000-0000-4000-8000-000000000002")!,
            deviceSessionID: UUID(uuidString: "00000000-0000-4000-8000-000000000003")!)
    }

    static func action(_ kind: ConnectionActionKind, label: String, enabled: Bool = true) -> ConnectionAction {
        ConnectionAction(kind: kind, label: CopyText(key: "action.\(label)", en: label),
                         detail: CopyText(key: "action.\(label).detail", en: "\(label) detail"),
                         availability: enabled ? .enabled : .disabled(reason: CopyText(key: "busy", en: "Busy now")))
    }

    static func view(_ state: ConnectionState, short: String = "Status", detail: String = "Status detail",
                     actions: [ConnectionAction] = []) -> ConnectionView {
        ConnectionView(state: state, status: StatusText(key: "status", short: short, detail: detail),
                       actions: actions, networkActions: false, networkMessage: nil)
    }

    /// A direct link to an unserved local endpoint; parsing it dials nothing.
    static func directLink() throws -> String {
        let descriptor: [String: Any] = [
            "version": 1, "server_id": "00000000-0000-4000-8000-000000000001",
            "endpoint_key": String(repeating: "11", count: 32), "addresses": ["127.0.0.1:9"],
        ]
        let encoded = try JSONSerialization.data(withJSONObject: descriptor, options: [.sortedKeys])
            .base64EncodedString().replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
        return "ferrex://connect/v1/" + encoded
    }

    static func profile(endpoint: String, identity: String? = nil, direct: Bool = false) -> ConnectionProfile {
        ConnectionProfile(savedEndpoint: endpoint, identity: identity ?? endpoint, serverId: nil, direct: direct)
    }
}
