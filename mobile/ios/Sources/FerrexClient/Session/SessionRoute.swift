import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// What the gate shows above, or instead of, the signed-in content.
///
/// Android's phone routes the same way (`FerrexNavGraph.routeOf`): an open
/// server picker wins, a bound session keeps Home, and otherwise the lifecycle
/// state picks Loading, Server, Sign in or Recovery.
public enum SessionRoute: Equatable, Sendable, SensitiveSessionValue {
    /// Checking a remembered or newly entered server.
    case loading
    /// Server address or connection link entry. `cancellable` while it answers
    /// Change server and the current session stays in place.
    case connect(cancellable: Bool)
    /// Sign-in to `server`: first sign-in, after sign-out, or after the login expired.
    case signIn(server: ServerKey)
    /// The session cannot be used now: recovery copy and actions.
    case recovery(NativeSessionFailure)
    /// Nothing covers the signed-in content.
    case content
}

/// The user-started command in flight, so its screen stays up while the owner
/// passes through intermediate states (a connect publishes `.connecting`; a
/// sign-in after sign-out reconnects first).
enum SessionActivity: Equatable, Sendable, SensitiveSessionValue {
    case idle
    case connecting
    case signingIn(server: ServerKey)
    /// Sign out is waiting for the server's revocation; sign-in shows at once,
    /// as Android's lifecycle moves to SignedOut as soon as Sign out is taken.
    case signingOut(server: ServerKey)
}

/// Pure routing rules, so every transition is testable without views.
enum SessionRouting {
    /// - Parameters:
    ///   - remembered: the last server the session named. A connection failure
    ///     the owner published by itself (a reconnect on launch, resume or a
    ///     network change) for a remembered server is a recovery with Reconnect,
    ///     not an empty connection screen.
    ///   - typedFailure: the failure belongs to an address the user just
    ///     entered; the connection screen shows it with the typed text.
    static func route(state: NativeSessionState, content: NativeSessionIdentity?, choosingServer: Bool,
                      activity: SessionActivity, remembered: ServerKey? = nil,
                      typedFailure: Bool = false) -> SessionRoute {
        if choosingServer || activity == .connecting { return .connect(cancellable: choosingServer) }
        if case .signingIn(let server) = activity { return .signIn(server: server) }
        if case .signingOut(let server) = activity { return .signIn(server: server) }
        if content != nil { return .content }
        switch state {
        case .failed(.connection(let reason)) where remembered != nil && !typedFailure:
            return .recovery(.connection(reason))
        case .noServer, .failed(.connection(_)): return .connect(cancellable: false)
        case .idle, .connecting: return .loading
        case .signedOut(let server, _), .authenticating(let server), .expired(let server): return .signIn(server: server)
        case .ready: return .content
        case .failed(let failure): return .recovery(failure)
        }
    }

    /// The verified session whose content stays mounted in `state`.
    ///
    /// While the same server's session reconnects or rides out an outage
    /// (`.idle`, `.connecting`, `.failed(.networkUnavailable)`, an outage whose
    /// last grant is still current), content stays, as Android keeps Home while
    /// a session is bound. It goes as soon as the state names another server,
    /// the session ends, or the last grant is no longer current.
    /// (`.failed(.backgrounded)` is no longer produced since background
    /// playback; it still carries content, as it did.)
    static func carriedContent(_ content: NativeSessionIdentity?, into state: NativeSessionState) -> NativeSessionIdentity? {
        switch state {
        case .ready(let identity): return identity
        case .connecting(let server): return same(content, server)
        case .idle(let server): return same(content, server)
        case .failed(.backgrounded), .failed(.networkUnavailable): return content
        case .failed(.unavailable(let server, _, let cachedContent, _)): return cachedContent ? same(content, server) : nil
        default: return nil
        }
    }

    private static func same(_ content: NativeSessionIdentity?, _ server: ServerKey?) -> NativeSessionIdentity? {
        guard let content else { return nil }
        guard let server else { return content }
        return server == content.server ? content : nil
    }

    /// A short line over the content while its session is not current, or nil.
    static func contentStatus(state: NativeSessionState, view: ConnectionView?) -> String? {
        switch state {
        case .idle, .connecting: return "Reconnecting…"
        case .failed(.networkUnavailable): return "Offline"
        case .failed(.unavailable(_, _, _, _)): return view?.status.short ?? "Server unavailable"
        default: return nil
        }
    }
}

/// A new login recreates private views even when the server, account and
/// scope match. An access renewal within the same login keeps its place.
public struct SessionContentKey: Hashable, Sendable, SensitiveSessionValue {
    public let server: ServerKey
    public let account: AccountKey
    private let serverID: String
    private let scope: NativeSessionScope
    private let login: UUID?

    public init(_ identity: NativeSessionIdentity) {
        server = identity.server
        account = identity.account
        serverID = identity.access.serverId
        scope = identity.scope
        login = identity.loginGeneration
    }
}

/// A server choice in progress: Change server from the lifecycle or from a
/// sign-in screen whose lifecycle has ended.
public struct SessionServerChoice: Equatable, Sendable, SensitiveSessionValue {
    /// The server in use when the choice opened, if any.
    public let current: ServerKey?
}
