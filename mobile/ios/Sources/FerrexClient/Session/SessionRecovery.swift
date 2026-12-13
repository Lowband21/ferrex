import FerrexFoundation
import FerrexPresentationCore

/// What the recovery screen shows for a failure.
///
/// A failure the shared lifecycle published (`unavailable`, `accessRejected`,
/// `clockMismatch`) shows the lifecycle's own copy and recovery actions, in
/// its order, as Android's `PhoneRecoverableScreen` does. A native failure has
/// no lifecycle view (the owner retired it), so it gets local copy and only the
/// native actions that can help.
public struct SessionRecovery: Equatable, SensitiveSessionValue {
    public let title: String
    public let detail: String
    public let actions: [SessionRecoveryAction]

    public init(failure: NativeSessionFailure, view: ConnectionView?) {
        self = Self.make(failure: failure, view: view)
    }

    private static func make(failure: NativeSessionFailure, view: ConnectionView?) -> SessionRecovery {
        switch failure {
        case .unavailable, .accessRejected, .clockMismatch:
            if let view {
                return SessionRecovery(title: view.status.short, detail: view.status.detail,
                                       actions: view.actions.map { SessionRecoveryAction.lifecycle($0) })
            }
        default:
            break
        }
        return native(failure)
    }

    private init(title: String, detail: String, actions: [SessionRecoveryAction]) {
        self.title = title
        self.detail = detail
        self.actions = actions
    }

    static var unfinishedSignOut: SessionRecovery {
        SessionRecovery(title: "Sign-out needs attention",
                        detail: "Access has stopped, but Ferrex couldn’t finish removing the saved session. "
                            + "Unlock this iPhone and return to Ferrex to retry.",
                        actions: [])
    }

    private static func native(_ failure: NativeSessionFailure) -> SessionRecovery {
        switch failure {
        case .connection(let reason):
            return SessionRecovery(title: "Can't connect", detail: SessionConnectionProblem.message(for: reason),
                                   actions: [.reconnect, .changeServer])
        case .networkUnavailable:
            return SessionRecovery(title: "You're offline",
                                   detail: "Ferrex reconnects when this iPhone is back online.", actions: [])
        case .localNetworkDenied:
            return SessionRecovery(title: "Local Network access is off",
                                   detail: "Allow Local Network access for Ferrex in Settings to reach a server on this network.",
                                   actions: [.openSettings])
        case .proxyChanged: // No longer produced; kept for older owners' states.
            return SessionRecovery(title: "Network settings changed",
                                   detail: "The system proxy changed. Reconnect to check the connection again.",
                                   actions: [.reconnect])
        case .backgrounded:
            return SessionRecovery(title: "Paused", detail: "Ferrex reconnects when you return to it.", actions: [])
        case .secureStorageUnavailable:
            return SessionRecovery(title: "Saved sign-in unavailable",
                                   detail: "Ferrex can't read its saved sign-in until this iPhone is unlocked. It tries again when you return.",
                                   actions: [])
        case .unavailable:
            return SessionRecovery(title: "Server unavailable",
                                   detail: "The server did not answer. Ferrex tries again automatically.", actions: [.reconnect])
        case .accessRejected:
            return SessionRecovery(title: "Access refused",
                                   detail: "This server refused access to its libraries for this account.", actions: [.reconnect])
        case .clockMismatch:
            return SessionRecovery(title: "Clock mismatch",
                                   detail: "This iPhone's clock disagrees with the server's. Check Date & Time in Settings.",
                                   actions: [.reconnect])
        }
    }
}

/// One action on a recovery, sign-in or connection screen.
public enum SessionRecoveryAction: Equatable, SensitiveSessionValue {
    /// One of the lifecycle's recovery actions, with its Rust-owned copy and availability.
    case lifecycle(ConnectionAction)
    /// Connect to the remembered server again.
    case reconnect
    /// Open this app's page in Settings.
    case openSettings
    /// Choose another server while no lifecycle offers Change server (a
    /// native connection failure, or after a sign-out ended the lifecycle).
    case changeServer
    /// Forget the server and its sign-in while no lifecycle offers Reset
    /// connection (after a sign-out): reconnects first, then takes Rust's own.
    case resetConnection
    /// After a failed Change server: connect to the server used before (its address).
    case returnToServer(String)

    public var label: String {
        switch self {
        case .lifecycle(let action): return action.label.en
        case .reconnect: return "Reconnect"
        case .openSettings: return "Open Settings"
        case .changeServer: return "Change server"
        case .resetConnection: return "Reset connection"
        case .returnToServer(let address): return "Return to \(SessionServerLabel.text(for: address))"
        }
    }

    /// One line on what it does (VoiceOver hint).
    public var hint: String {
        switch self {
        case .lifecycle(let action): return action.detail.en
        case .reconnect: return "Connects to this server again."
        case .openSettings: return "Opens Ferrex in Settings."
        case .changeServer: return "Connect to a different server."
        case .resetConnection: return "Forgets this server and its sign-in on this iPhone."
        case .returnToServer: return "Connects to the server you used before."
        }
    }

    /// Why it cannot be taken now, in Rust-owned copy; nil when it can.
    public var disabledReason: String? {
        guard case .lifecycle(let action) = self, case .disabled(let reason) = action.availability else { return nil }
        return reason.en
    }

    public var symbol: String {
        switch self {
        case .lifecycle(let action): return Self.symbol(for: action.kind)
        case .reconnect: return "arrow.clockwise"
        case .openSettings: return "gearshape"
        case .changeServer: return Self.symbol(for: .changeServer)
        case .resetConnection: return Self.symbol(for: .resetConnection)
        case .returnToServer: return "arrow.uturn.backward"
        }
    }

    /// Ends the session or forgets the server: confirmed before it runs.
    public var isDestructive: Bool {
        switch self {
        case .lifecycle(let action): return action.kind == .signOut || action.kind == .resetConnection
        case .resetConnection: return true
        case .reconnect, .openSettings, .changeServer, .returnToServer: return false
        }
    }

    static func symbol(for kind: ConnectionActionKind) -> String {
        switch kind {
        case .retry: return "arrow.clockwise"
        case .signOut: return "rectangle.portrait.and.arrow.right"
        case .changeServer: return "server.rack"
        case .resetConnection: return "arrow.counterclockwise"
        case .diagnostics: return "doc.text.magnifyingglass"
        case .clearCache: return "xmark.bin"
        case .quit: return "power"
        }
    }
}
