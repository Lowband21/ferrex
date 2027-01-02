import Foundation
import UIKit
import FerrexFoundation
import FerrexPresentationCore

/// The live `SessionRuntime`: `NativeAuthorityOwner`'s public surface, unchanged.
///
/// The session model installs `onChange` and `onHostRequest`; nothing else in
/// the app may replace them on this owner.
@MainActor
public final class LiveSessionRuntime: SessionRuntime, SessionDeviceSignIn {
    /// The wrapped owner, for integration that needs more than the session
    /// (playback). Product screens use the runtime and the session model.
    public let owner: NativeAuthorityOwner

    public init(owner: NativeAuthorityOwner) {
        self.owner = owner
    }

    /// The product composition: this app's own Keychain service and selection
    /// key, a generic default label and the phone's recovery capabilities. Building
    /// it starts nothing; `start()` does.
    public static func product() -> LiveSessionRuntime {
        LiveSessionRuntime(owner: NativeAuthorityOwner(
            identity: productIdentity(deviceName: UIDevice.current.model),
            cacheDirectory: URL.cachesDirectory.appendingPathComponent("FerrexClient", isDirectory: true)))
    }

    /// Fixed names, set independently of the bundle ID (`app.ferrex.client`).
    /// Changing them after a release orphans every stored session.
    public static func productIdentity(deviceName: String) -> NativeClientIdentity {
        NativeClientIdentity(keychainService: "app.ferrex.client", selectionKey: "client-selection-v1",
                             deviceName: deviceName,
                             capabilities: NativeClientIdentity.phoneActions(canExportDiagnostics: true))
    }

    public var state: NativeSessionState { owner.session.state }
    public var view: ConnectionView? { owner.session.view }
    public var restorations: UInt64 { owner.session.restorations }
    public var onChange: (@MainActor () -> Void)? {
        get { owner.onChange }
        set { owner.onChange = newValue }
    }
    public var onHostRequest: (@MainActor (NativeHostRequest) -> Void)? {
        get { owner.onHostRequest }
        set { owner.onHostRequest = newValue }
    }
    public var playerSignInURL: URL? { owner.playerSignInURL }
    public var deviceSignIn: (any SessionDeviceSignIn)? { self }
    public var phone: (any SessionPhone)? { owner }
    public var proposedDeviceName: String { owner.proposedDeviceName }

    public func start() throws { try owner.start() }
    public func stop() { owner.stop() }
    public func connect(input: String) async throws {
        do { try await owner.connect(input: input) } catch { throw SessionConnectionProblem(connectError: error) }
    }
    public func reconnect() async throws {
        do { try await owner.reconnect() } catch { throw SessionConnectionProblem(connectError: error) }
    }
    public func login(username: String, password: String) async throws {
        try await login(username: username, password: password, deviceName: proposedDeviceName)
    }
    public func login(username: String, password: String, deviceName: String, code: NativeSignInCode? = nil) async throws {
        do { try await owner.login(username: username, password: password, deviceName: deviceName, code: code) }
        catch { throw SessionSignInProblem(signInError: error) }
    }
    public func rememberDevice(password: String) async throws {
        do { try await owner.rememberDevice(password: password) } catch { throw SessionSignInProblem(signInError: error) }
    }
    public func logout() async throws {
        do { try await owner.logout() } catch { throw SessionSignOutProblem(signOutError: error) }
    }
    public func perform(_ action: ConnectionActionKind) { owner.perform(action) }
    public func cancelServerChoice() { owner.cancelServerChoice() }
    public func send(_ request: NativeRequest) async throws -> NativeResponse { try await owner.send(request) }
    public func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket {
        try owner.openWebSocket(request)
    }
}
