import SwiftUI
import FerrexFoundation
import FerrexPresentationCore

/// What code above the gate needs to hear from it. The session model lives
/// inside `SessionGate`, and the signed-in content unmounts when a session
/// ends, so anything that must see every state (the shell unbinding on
/// sign-out) or act on every cache clear is wired here, from above the gate:
///
/// ```swift
/// SessionGate { ... }
///     .environment(\.sessionGateHooks, SessionGateHooks(
///         stateChanged: { [shell] state in shell.follow(ShellSessionPhase(state)) },
///         clearCaches: { server, account in ... }))
/// ```
public struct SessionGateHooks: Sendable {
    /// Called with the session state when the gate starts, then after every change.
    public var stateChanged: (@MainActor @Sendable (NativeSessionState) -> Void)?
    /// The owner purged its resume cache for this scope (`account` nil for the
    /// whole server); the app's own image and media caches clear theirs.
    public var clearCaches: (@MainActor @Sendable (ServerKey, AccountKey?) -> Void)?

    public init(stateChanged: (@MainActor @Sendable (NativeSessionState) -> Void)? = nil,
                clearCaches: (@MainActor @Sendable (ServerKey, AccountKey?) -> Void)? = nil) {
        self.stateChanged = stateChanged
        self.clearCaches = clearCaches
    }
}

private struct SessionGateHooksKey: EnvironmentKey {
    static let defaultValue = SessionGateHooks()
}

extension EnvironmentValues {
    /// The gate's hooks; none by default.
    public var sessionGateHooks: SessionGateHooks {
        get { self[SessionGateHooksKey.self] }
        set { self[SessionGateHooksKey.self] = newValue }
    }
}

extension SessionModel {
    /// Connects the gate's hooks: the state now and after every change, and
    /// every cache clear the owner asks for.
    func attach(_ hooks: SessionGateHooks) {
        onClearCaches = hooks.clearCaches
        onStateChange = hooks.stateChanged
    }
}
