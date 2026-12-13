import Foundation
import FerrexPresentationCore

/// What product screens route on. It is a projection of the shared connection
/// lifecycle's view (`ConnectionState`) plus the native owner's own phases
/// (dialing the route, a sign-in in flight, platform failures); it never decides
/// authority itself. Server values are Rust's stable connection identities,
/// never route URLs.
public enum NativeSessionState: Equatable, Sendable {
    /// No server is chosen: first run, or after Reset connection.
    case noServer(NoServerReason?)
    /// A server is remembered but nothing is connected yet; `reconnect()` starts.
    case idle(server: ServerKey)
    /// Dialing the route, reading the stored session or verifying access.
    case connecting(server: ServerKey?)
    /// The server is known and no session is: show sign-in.
    case signedOut(server: ServerKey, reason: SignedOutReason)
    /// A sign-in request is in flight.
    case authenticating(server: ServerKey)
    /// Verified and current: requests, sockets, cache and playback are available.
    case ready(NativeSessionIdentity)
    /// The login can no longer be refreshed: show sign-in again.
    case expired(server: ServerKey)
    /// The session cannot be used now.
    case failed(NativeSessionFailure)

    /// The server the state concerns, when one is known.
    public var server: ServerKey? {
        switch self {
        case .noServer: return nil
        case .idle(let server), .signedOut(let server, _), .authenticating(let server), .expired(let server): return server
        case .connecting(let server): return server
        case .ready(let identity): return identity.authority.server
        case .failed(let failure): return failure.server
        }
    }

    /// The verified session, only while `.ready`.
    public var identity: NativeSessionIdentity? {
        if case .ready(let identity) = self { return identity }
        return nil
    }

    /// The app should present its sign-in flow.
    public var needsSignIn: Bool {
        switch self {
        case .signedOut, .expired: return true
        default: return false
        }
    }
}

/// Password logins can use the account's normal permissions. PIN logins
/// remain restricted to the server's viewing policy, including on refresh.
public enum NativeSessionScope: String, Codable, Sendable {
    case full
    case playback
}

/// The verified session. Product controllers bind to `authority` (navigation,
/// play intent, collection save) and scope caches by it and `access`.
///
/// `access` is renewed by every verification (about every 30 s), so the whole
/// `.ready` value changes then too. Key reloads and `.task(id:)` on `authority`
/// (whose `epoch` changes only when the session does), not on the state.
///
/// Every ready session is device-bound: it was signed in through device login,
/// so the server knows this device and accepts it on the remote channel.
public struct NativeSessionIdentity: Equatable, Sendable {
    public let authority: Authority
    public let access: AccessSnapshot
    /// This device's own stable identity for the server (`DeviceSigningIdentity`);
    /// it survives sign-out. The remote protocol's device key
    /// (`client_device_id`) is this value.
    public let deviceID: UUID
    /// The server's record of this device for the signed-in account (its device
    /// session). Enrolment and PIN endpoints call this `device_id`; it is not
    /// `deviceID`. A refresh keeps it; a new sign-in may replace it.
    public let deviceSessionID: UUID
    /// Stays constant through credential rotation and changes on sign-in.
    /// Only synthetic sessions may omit it.
    public let loginGeneration: UUID?
    public let scope: NativeSessionScope

    public init(authority: Authority, access: AccessSnapshot, deviceID: UUID, deviceSessionID: UUID,
                loginGeneration: UUID? = nil, scope: NativeSessionScope = .full) {
        self.authority = authority
        self.access = access
        self.deviceID = deviceID
        self.deviceSessionID = deviceSessionID
        self.loginGeneration = loginGeneration
        self.scope = scope
    }

    public var server: ServerKey { authority.server }
    public var account: AccountKey { authority.account }
}

public enum NativeSessionFailure: Error, Equatable, Sendable {
    /// The address or connection link could not be used.
    case connection(NativeConnectionFailure)
    /// No usable network path. Recovers when the path returns.
    case networkUnavailable
    /// Local Network access is denied in Settings.
    case localNetworkDenied
    /// Not produced any more: a proxy change stops only direct-route media
    /// (`NativePlaybackStop.proxyIsolation`). Kept so switches stay exhaustive.
    case proxyChanged
    /// Not produced since background playback: leaving the foreground
    /// withdraws nothing. Kept so existing switches stay exhaustive.
    case backgrounded
    /// The Keychain or the session's durable records could not be read or written
    /// (for example before first unlock). Identity was not replaced.
    case secureStorageUnavailable
    /// The shared lifecycle's outage: the server did not answer or answered in a
    /// way the client cannot use. `cachedContent` means the last grant is still
    /// current, so cached content may stay on screen.
    case unavailable(server: ServerKey, cause: OutageCause, cachedContent: Bool, retryAtUS: UInt64?)
    /// The server refused content access, or its answer could not be verified.
    case accessRejected(server: ServerKey, refusal: AccessRefusal)
    /// The server's clock disagrees with its own verification interval.
    case clockMismatch(server: ServerKey)

    public var server: ServerKey? {
        switch self {
        case .unavailable(let server, _, _, _), .accessRejected(let server, _), .clockMismatch(let server): return server
        default: return nil
        }
    }

    /// The owner retries on its own (path return, foreground, lifecycle backoff).
    public var recoversAutomatically: Bool {
        switch self {
        case .networkUnavailable, .backgrounded: return true
        case .unavailable(_, let cause, _, _): return cause == .unreachable || cause == .accessLapsed
        default: return false
        }
    }
}

/// Why `connect` could not reach a usable route. Messages never carry the
/// typed address or the direct bridge's secret route.
public enum NativeConnectionFailure: Error, Equatable, Sendable {
    /// Not a server address or connection link.
    case invalidAddress
    /// A plain `http://` address. iOS signs in only over HTTPS or the direct route.
    case insecureAddress
    /// A connection code link could not be looked up.
    case codeUnavailable
    /// No direct route from this network.
    case noDirectRoute
    /// The server's identity no longer matches its connection link.
    case identityMismatch
    /// The direct connection could not start or was closed.
    case directUnavailable
    /// The server could not be reached.
    case unreachable
}

/// Why `login` or `rememberDevice` did not sign in.
public enum NativeSignInFailure: Error, Equatable, Sendable {
    case invalidDeviceName
    /// The server refused it: 401 for wrong credentials, 403 for a disabled
    /// account or a device the server will not accept, 404 for an unknown
    /// account, 429 when rate limited.
    case refused(status: Int)
    /// No answer arrived.
    case unreachable
    /// The answer was not a complete, full-scope, device-bound session.
    case invalidResponse
    /// `rememberDevice` was answered for another account; nothing changed.
    case accountMismatch
}

/// Work only the app can do, requested by a recovery action the app said it
/// can execute (`NativeClientIdentity.capabilities`).
public enum NativeHostRequest: Equatable, Sendable {
    /// Show the server picker. Answer with `connect(input:)` or `cancelServerChoice()`.
    case chooseServer(current: ServerKey?)
    /// Export redacted diagnostics.
    case exportDiagnostics
    /// Clear the app's own scoped media and image caches; the owner has
    /// already cleared its resume cache for this scope.
    case clearCaches(server: ServerKey, account: AccountKey?)
}
