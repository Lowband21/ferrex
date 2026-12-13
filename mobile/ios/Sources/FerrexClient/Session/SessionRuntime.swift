import FerrexFoundation
import FerrexPresentationCore

/// The session owner as product screens see it: FerrexFoundation's typed
/// session state and the public commands of `NativeAuthorityOwner`, behind a
/// protocol so views and tests run on fakes.
///
/// `LiveSessionRuntime` is the live adapter; it wraps the owner and never
/// edits it. Values are FerrexFoundation's own public types
/// (`NativeSessionState`, the lifecycle's `ConnectionView`,
/// `NativeHostRequest`), so this slice keeps no parallel state machine: Rust
/// decides the connection, the owner projects it, and the session model only
/// chooses which screen shows it.
///
/// Commands throw this slice's own problem types, translated once at the
/// boundary (`LiveSessionRuntime`): `connect` and `reconnect` throw
/// `SessionConnectionProblem`, `login` and `rememberDevice` throw
/// `SessionSignInProblem`, `logout` throws `SessionSignOutProblem`. `send`
/// and `openWebSocket` throw FerrexFoundation's `NativeRequestError`.
@MainActor
public protocol SessionRuntime: AnyObject {
    /// The typed state product screens route on.
    var state: NativeSessionState { get }
    /// The shared lifecycle's current view while one runs: Rust-owned status
    /// copy (`status`) and recovery actions (`actions`).
    var view: ConnectionView? { get }
    /// Called after every published transition of `state` or `view`.
    var onChange: (@MainActor () -> Void)? { get set }
    /// Work only the app can do, for the recovery actions it advertised.
    var onHostRequest: (@MainActor (NativeHostRequest) -> Void)? { get set }
    /// User-selected display name for device login, when supported.
    var deviceSignIn: (any SessionDeviceSignIn)? { get }

    /// Optional device-bound PIN and trust operations on this session.
    var phone: (any SessionPhone)? { get }

    /// Starts platform observation and publishes the remembered server.
    func start() throws
    func stop()
    /// Dials an HTTPS address or connection link and starts the shared
    /// lifecycle on it. Failures are published, and thrown as
    /// `SessionConnectionProblem`.
    func connect(input: String) async throws
    /// Connects to the remembered server again.
    func reconnect() async throws
    /// Device-bound password sign-in on the connected server (U3). Refusals
    /// throw `SessionSignInProblem`.
    func login(username: String, password: String) async throws
    /// Signs the current account in again with this device's key and
    /// `remember_device`, which device enrolment needs.
    func rememberDevice(password: String) async throws
    /// Signs this device out and revokes the session on the server.
    func logout() async throws
    /// Takes one of `view`'s enabled recovery actions.
    func perform(_ action: ConnectionActionKind)
    /// Answers `NativeHostRequest.chooseServer` without a choice.
    func cancelServerChoice()
    /// One request through the verified session's route (U2's request seam).
    func send(_ request: NativeRequest) async throws -> NativeResponse
    /// A WebSocket on the verified session's route (U2's socket seam).
    func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket
}

public extension SessionRuntime {
    var phone: (any SessionPhone)? { nil }
}

/// Grants refer to one currently verified password login. PIN sign-in is
/// only available with an explicit local choice saved by this phone.
@MainActor
public protocol SessionPhone: AnyObject {
    var deviceGrant: NativeDeviceGrant? { get }
    var pinProfile: NativePINProfile? { get }
    func login(pin: String, profile: NativePINProfile) async throws
    func forgetPIN(_ profile: NativePINProfile) throws
    func enrollmentStatus(for grant: NativeDeviceGrant, currentPhoneOnly: Bool) async throws -> NativeEnrollmentStatus
    func enrollPIN(_ pin: String, confirmation: String, status: NativeEnrollmentStatus,
                   for grant: NativeDeviceGrant) async throws -> NativeEnrollmentStatus
    func enablePINSignIn(for grant: NativeDeviceGrant) async throws
    func rememberDevice(password: String) async throws
}

extension NativeAuthorityOwner: SessionPhone {}

/// User-visible label proposed and sent at password sign-in.
@MainActor
public protocol SessionDeviceSignIn: AnyObject {
    /// The device name offered by default.
    var proposedDeviceName: String { get }
    /// Signs in and registers this device as `deviceName`; refusals throw
    /// `SessionSignInProblem`, as `SessionRuntime.login` does.
    func login(username: String, password: String, deviceName: String) async throws
}

/// Session features that wait on foundation work, each with the readiness
/// report item that closes it (nil where the report has none). None is
/// presented in the app until it lands.
public enum SessionPendingFeature: CaseIterable, Sendable {
    /// Approving or setting up a TV from this phone: the PIN proof and the
    /// tv-authorize parser (device-bound sign-in and `rememberDevice` exist).
    case tvAuthorization
    /// Redacted diagnostics export (`NativeHostRequest.exportDiagnostics`); the
    /// phone does not advertise it until the redacting logger exists.
    case diagnosticsExport
    /// The server's setup status (AUTH-02: "Server action required", setup
    /// copy, Check again). The owner's probe reads `api/v1/setup/status` but
    /// does not expose it, so sign-in against an unconfigured server shows the
    /// ordinary form; it needs a FerrexFoundation API (no readiness-report item yet).
    case serverSetupStatus

    public var reportItems: [String] {
        switch self {
        case .tvAuthorization: return ["U10", "U22"]
        case .diagnosticsExport: return ["U23"]
        case .serverSetupStatus: return []
        }
    }
}
