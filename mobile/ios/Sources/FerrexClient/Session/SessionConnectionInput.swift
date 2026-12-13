import Foundation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

/// A server address or connection link the connection screen accepted.
///
/// It is checked offline by the shared parser (`isDirectoryConnectionLink`,
/// `connectionProfile`) before the owner sees it, because the owner retires
/// the current session before it dials: a typo must never cost a session.
public enum SessionConnectionInput: Equatable, Sendable, SensitiveSessionValue {
    /// An HTTPS server address; `identity` is Rust's stable server identity.
    case address(endpoint: String, identity: String)
    /// A direct (`ferrex://connect/`) connection link.
    case direct(endpoint: String, identity: String)
    /// A directory connection-code link, looked up when Connect is pressed.
    case connectionCode(link: String)

    public static func validate(_ text: String) -> Result<SessionConnectionInput, SessionConnectionProblem> {
        let input = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !input.isEmpty else { return .failure(.connection(.invalidAddress)) }
        // A code link also parses as a plain HTTPS address; ask first.
        if isDirectoryConnectionLink(input: input) { return .success(.connectionCode(link: input)) }
        let profile: ConnectionProfile
        do {
            profile = try connectionProfile(input: input)
        } catch {
            return .failure(.connection(SessionConnectionProblem.failure(forAny: error)))
        }
        if profile.direct { return .success(.direct(endpoint: profile.savedEndpoint, identity: profile.identity)) }
        guard isHTTPS(profile.savedEndpoint) else {
            return .failure(.insecureAddress(suggestion: httpsSuggestion(for: input)))
        }
        return .success(.address(endpoint: profile.savedEndpoint, identity: profile.identity))
    }

    /// The HTTPS form of a plain HTTP or schemeless address, when the shared
    /// parser accepts it. The parser reads a schemeless address as HTTP.
    static func httpsSuggestion(for input: String) -> String? {
        let candidate: String
        if input.lowercased().hasPrefix("http://") {
            candidate = "https://" + String(input.dropFirst("http://".count))
        } else if !input.contains("://") {
            candidate = "https://" + input
        } else {
            return nil
        }
        guard let profile = try? connectionProfile(input: candidate), !profile.direct,
              isHTTPS(profile.savedEndpoint) else { return nil }
        return profile.savedEndpoint
    }

    /// iOS connects only over HTTPS or the direct route (U12 keeps plain HTTP
    /// out; DirectConnectionHost refuses it as `.insecureAddress`).
    static func isHTTPS(_ endpoint: String) -> Bool {
        endpoint.lowercased().hasPrefix("https://")
    }
}

/// Why the connection screen cannot use an address, or why connecting failed.
public enum SessionConnectionProblem: Error, Equatable, Sendable, SensitiveSessionValue {
    /// A typed connection failure, from the shared parser or the owner's dial.
    case connection(NativeConnectionFailure)
    /// A plain HTTP address: iOS connects over HTTPS or a direct link (U12).
    case insecureAddress(suggestion: String?)
    /// Change server named the server already in use.
    case alreadyCurrent
    /// The connection could not be saved on this device.
    case secureStorageUnavailable
    /// A newer connection replaced this one, or the owner could not take it now.
    case notCurrent

    /// A failure the owner published and threw for `connect` or `reconnect`.
    public init(_ failure: NativeSessionFailure) {
        switch failure {
        case .connection(.insecureAddress): self = .insecureAddress(suggestion: nil)
        case .connection(let reason): self = .connection(reason)
        case .secureStorageUnavailable: self = .secureStorageUnavailable
        default: self = .notCurrent
        }
    }

    /// Any error a connect threw. The live runtime translates the owner's
    /// errors with this, so the session model only ever sees this type.
    /// Cancelled and superseded attempts are `.notCurrent`.
    public init(connectError error: any Error) {
        switch error {
        case let problem as SessionConnectionProblem: self = problem
        case let failure as NativeSessionFailure: self = SessionConnectionProblem(failure)
        case let failure as ConnectError: self = .connection(Self.failure(for: failure))
        case let failure as SessionVault.Failure: self = failure == .stale ? .notCurrent : .secureStorageUnavailable
        case is SecretStoreError: self = .secureStorageUnavailable
        default: self = .notCurrent
        }
    }

    /// The shared parser's error, if it is one; anything else is `.unreachable`.
    static func failure(forAny error: any Error) -> NativeConnectionFailure {
        guard let error = error as? ConnectError else { return .unreachable }
        return failure(for: error)
    }

    /// The shared parser's typed errors, as FerrexFoundation classifies a dial.
    static func failure(for error: ConnectError) -> NativeConnectionFailure {
        switch error {
        case .InvalidProfile: return .invalidAddress
        case .CodeUnavailable: return .codeUnavailable
        case .NoDirectRoute: return .noDirectRoute
        case .IdentityMismatch: return .identityMismatch
        case .RuntimeUnavailable, .Unavailable, .Closed: return .directUnavailable
        }
    }

    public var message: String {
        switch self {
        case .connection(let failure): return Self.message(for: failure)
        case .insecureAddress: return Self.message(for: .insecureAddress)
        case .alreadyCurrent: return "Ferrex already uses this server."
        case .secureStorageUnavailable:
            return "This iPhone could not save the connection. Unlock it, then try again."
        case .notCurrent: return "Connection request is no longer current."
        }
    }

    /// Copy for each typed failure; never the typed address or a route.
    static func message(for failure: NativeConnectionFailure) -> String {
        switch failure {
        case .invalidAddress: return "Enter a valid server address or Ferrex connection link."
        case .insecureAddress: return "Ferrex on iPhone connects over HTTPS. Enter an https:// address or a connection link."
        case .codeUnavailable:
            return "Could not look up that connection. Check the code link or ask the owner for a new one."
        case .noDirectRoute:
            return "No direct route to the server from this network. Try another network, or ask the server owner about a port forward."
        case .identityMismatch: return "The server identity changed. Import a fresh connection from its owner."
        case .directUnavailable: return "A direct connection is unavailable. Check the server address and UDP access."
        case .unreachable: return "The server could not be reached. Check the address and your network."
        }
    }
}

/// How a server identity reads on screen.
public enum SessionServerLabel {
    private static let directPrefix = "ferrex://server/"

    /// An HTTPS server by its address without the scheme; a direct server by its id.
    public static func text(for server: ServerKey) -> String {
        if server.hasPrefix(directPrefix) {
            let id = server.dropFirst(directPrefix.count).split(separator: "/").first.map { String($0) } ?? ""
            return id.isEmpty ? "Direct server" : "Direct server \(id)"
        }
        for scheme in ["https://", "http://"] where server.lowercased().hasPrefix(scheme) {
            return String(server.dropFirst(scheme.count))
        }
        return server
    }

    /// The server as text the connection field accepts, when it is one. An
    /// HTTPS server's identity is its address; a direct server's identity is
    /// not a route, and only its connection link can be entered.
    public static func enterable(_ server: ServerKey?) -> String? {
        guard let server, SessionConnectionInput.isHTTPS(server) else { return nil }
        return server
    }
}
