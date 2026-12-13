import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// The app's session as the shell routes on it: a projection of `NativeSessionState`
/// that the Session slice hands to `PhoneShellModel.follow(_:)`.
public enum ShellSessionPhase: Hashable, Sendable {
    /// No account: no server chosen, signed out, or the login expired. Navigation
    /// unbinds and the stored shell state of the account it was bound to is
    /// cleared (Android: signing out drops the stack and its stored bytes).
    case signedOut
    /// A session exists but is not verified right now: launch, connecting, a
    /// sign-in in flight, background, an outage or a lapsed grant. Navigation
    /// keeps its binding and frames; nothing is cleared.
    case pending
    /// Verified: navigation is bound to this account and restores what it stored.
    case ready(ShellAccountScope)
}

extension ShellSessionPhase {
    /// The phase for `state`. Only a real withdrawal (`noServer`, `signedOut`,
    /// `expired`) unbinds; every transient state, `failed(.backgrounded)` included,
    /// keeps the binding, so a trip to Control Center never resets to Home.
    public init(_ state: NativeSessionState, loginGeneration: ShellLoginGeneration = .unexposed) {
        switch state {
        case .noServer, .signedOut, .expired:
            self = .signedOut
        case .idle, .connecting, .authenticating, .failed:
            self = .pending
        case .ready(let identity):
            let login = identity.loginGeneration.map { ShellLoginGeneration.known($0.uuidString.lowercased()) }
            self = .ready(ShellAccountScope(session: identity, loginGeneration: login ?? loginGeneration))
        }
    }
}

/// Which login stored shell state belongs to (Android `RouteRestoreIdentity.loginGeneration`).
///
/// The live session owner supplies an opaque generation minted at sign-in
/// and retained when refreshing. Synthetic sessions can supply their own.
public enum ShellLoginGeneration: Hashable, Sendable {
    /// The login's own generation, minted once per sign-in.
    case known(String)
    /// A synthetic session with no login record.
    case unexposed

    var value: String {
        switch self {
        case .known(let value): value
        case .unexposed: "unexposed"
        }
    }
}

/// The signed-in account the shell binds navigation and stored state to.
public struct ShellAccountScope: Hashable, Sendable {
    /// What navigation binds to (D6): account, server, session epoch and corpus revision.
    public let authority: Authority
    /// The server's identity from the access grant (`AccessSnapshot.serverId`).
    public let serverID: String
    public let loginGeneration: ShellLoginGeneration
    /// Keep a real login bound to both the signing device and the server's
    /// device registration. Synthetic sessions have no persisted login.
    private(set) var deviceID: UUID?
    private(set) var deviceSessionID: UUID?
    /// Access can change while the navigation authority and epoch stay equal.
    public let policyRevision: Int64
    public let fullAccess: Bool
    /// The libraries the account may browse: canonical lowercase UUIDs, at most
    /// 256 (Rust refuses a longer `Permitted`), in stable order.
    public let permittedLibraries: [LibraryKey]

    public init(authority: Authority, serverID: String, loginGeneration: ShellLoginGeneration,
                permittedLibraries: [String], policyRevision: Int64 = 0, fullAccess: Bool = true) {
        self.authority = authority
        self.policyRevision = policyRevision
        self.fullAccess = fullAccess
        self.serverID = serverID
        self.loginGeneration = loginGeneration
        var kept: [LibraryKey] = []
        for id in permittedLibraries where ShellKeys.isUUID(id) {
            let key = id.lowercased()
            if !kept.contains(key) { kept.append(key) }
            if kept.count == ShellKeys.maximumWindow { break }
        }
        self.permittedLibraries = kept.sorted()
    }

    /// The scope of a verified FerrexFoundation session. A renewed grant that
    /// changes only its timestamps gives an equal scope, so following it is a no-op.
    public init(session: NativeSessionIdentity, loginGeneration: ShellLoginGeneration) {
        self.init(authority: session.authority, serverID: session.access.serverId,
                  loginGeneration: loginGeneration, permittedLibraries: session.access.permittedLibraryIds,
                  policyRevision: session.access.policyRevision, fullAccess: session.scope == .full)
        if session.loginGeneration != nil {
            deviceID = session.deviceID
            deviceSessionID = session.deviceSessionID
        }
    }

    /// A different content policy or library set requires fresh resolution,
    /// including for targets with no stored library hint and for collections.
    func hasSameAccess(as other: ShellAccountScope) -> Bool {
        identity == other.identity && policyRevision == other.policyRevision && fullAccess == other.fullAccess
            && deviceID == other.deviceID && deviceSessionID == other.deviceSessionID
            && Set(permittedLibraries) == Set(other.permittedLibraries)
    }

    /// The envelope's owner (Rust `ShellIdentity`). The server key is Rust's stable
    /// connection identity, never a route URL.
    var identity: ShellIdentity {
        ShellIdentity(serverUrl: authority.server, accountId: authority.account,
                      loginGeneration: loginGeneration.value, serverId: serverID)
    }

    /// Whether this scope's state can be stored: Rust's envelope decode refuses an
    /// identity with a blank or overlong part, so such a scope stores nothing.
    var storesState: Bool {
        [authority.server, authority.account, loginGeneration.value, serverID].allSatisfy(ShellKeys.isPresent)
    }

    var storeScope: ShellStoreScope {
        ShellStoreScope(server: authority.server, account: authority.account)
    }
}

/// Checks the shell applies before a key crosses into Rust. Media, library and
/// collection keys lift through `Uuid::parse_str`, and a failed lift traps, so
/// anything that is not a UUID is refused here (Android `isUuid`).
enum ShellKeys {
    /// Rust's `MAX_WINDOW`.
    static let maximumWindow = 256

    static func isUUID(_ value: String) -> Bool {
        guard value.utf8.count == 36, let uuid = UUID(uuidString: value) else { return false }
        return uuid.uuidString.lowercased() == value.lowercased()
    }

    /// Rust's `present`: not blank and at most 2048 UTF-8 bytes.
    static func isPresent(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && value.utf8.count <= 2048
    }

    /// A host route kept for a frame: not blank and at most 8192 UTF-8 bytes (Rust's `MAX_ROUTE`).
    static func route(_ value: String?) -> String? {
        guard let value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              value.utf8.count <= 8192 else { return nil }
        return value
    }
}

extension ItemKey {
    var shellKeysAreValid: Bool {
        ShellKeys.isUUID(media) && (series.map(ShellKeys.isUUID) ?? true) && (library.map(ShellKeys.isUUID) ?? true)
    }
}

extension SeriesSelection {
    var shellKeysAreValid: Bool {
        ShellKeys.isUUID(season) && (episode.map(ShellKeys.isUUID) ?? true)
    }
}

extension Surface {
    var shellKeysAreValid: Bool {
        switch self {
        case .detail(let item): item.shellKeysAreValid
        case .collectionMembers(let collection): ShellKeys.isUUID(collection)
        case .root, .search, .settings, .editor: true
        }
    }
}
