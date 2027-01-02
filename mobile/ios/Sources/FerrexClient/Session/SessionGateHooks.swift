import SwiftUI
import FerrexFoundation
import FerrexPresentationCore

/// What code above the gate needs to hear from it. The session model lives
/// inside `SessionGate`, and the signed-in content unmounts when a session
/// ends, so anything that must see every state (the shell unbinding on
/// sign-out) or act on every cache clear is wired here, from above the gate:
///
/// `ClientAppModel` builds them (`hooks`) and `FerrexClientRoot` puts them in
/// the gate's environment; the app model also attaches them itself when it
/// starts, so the shell follows the state before the first frame.
public struct SessionGateHooks: Sendable {
    /// Called with the session state when the gate starts, then after every change.
    public var stateChanged: (@MainActor @Sendable (NativeSessionState) -> Void)?
    /// The owner purged its resume cache for this scope (`account` nil for the
    /// whole server); the app's own image and media caches clear theirs.
    public var clearCaches: (@MainActor @Sendable (ServerKey, AccountKey?) -> Void)?
    /// The server is back in the same session, after an outage of any length.
    public var restored: (@MainActor @Sendable () -> Void)?

    public init(stateChanged: (@MainActor @Sendable (NativeSessionState) -> Void)? = nil,
                clearCaches: (@MainActor @Sendable (ServerKey, AccountKey?) -> Void)? = nil,
                restored: (@MainActor @Sendable () -> Void)? = nil) {
        self.stateChanged = stateChanged
        self.clearCaches = clearCaches
        self.restored = restored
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
    /// Connects the gate's hooks: the state now and after every change, every
    /// cache clear the owner asks for, and every return of the server.
    func attach(_ hooks: SessionGateHooks) {
        onClearCaches = hooks.clearCaches
        onRestored = hooks.restored
        onStateChange = hooks.stateChanged
    }
}

extension View {
    /// Runs `read` each time the server is back in the same session, so the
    /// page reads again what an outage left unread. Never repeat a write here.
    func onServerReturn(_ read: @escaping @MainActor () -> Void) -> some View {
        modifier(ServerReturn(read: read))
    }
}

private struct ServerReturn: ViewModifier {
    @Environment(SessionModel.self) private var session: SessionModel?
    let read: @MainActor () -> Void

    func body(content: Content) -> some View {
        content.onChange(of: session?.restorations ?? 0) { _, _ in read() }
    }
}
