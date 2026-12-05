import Foundation
import FerrexFoundation
import FerrexPresentationCore

// The Account destination's dependencies, as protocols so views and tests run
// on fakes. Each default implementation is an explicit seam: it says "not
// available in this build" and never pretends to have data.

/// The session facts and recovery actions the Account destination shows.
/// `connection` is the shared lifecycle's view: its actions, their order,
/// copy and availability are Rust's; `perform` takes one of them.
@MainActor
public protocol AccountSettingsSession: AnyObject {
    var state: NativeSessionState { get }
    var connection: ConnectionView? { get }
    func perform(_ action: ConnectionActionKind)
}

/// `AccountSettingsSession` over FerrexFoundation's typed session (U2): reads
/// `NativeSession`, which is observable, and performs actions with the
/// owner's `perform(_:)`.
@MainActor
public final class NativeAccountSettingsSession: AccountSettingsSession {
    private let session: NativeSession
    private let performAction: @MainActor (ConnectionActionKind) -> Void

    public init(session: NativeSession, perform: @escaping @MainActor (ConnectionActionKind) -> Void) {
        self.session = session
        self.performAction = perform
    }

    public convenience init(owner: NativeAuthorityOwner) {
        self.init(session: owner.session, perform: { [weak owner] action in owner?.perform(action) })
    }

    public var state: NativeSessionState { session.state }
    public var connection: ConnectionView? { session.view }
    public func perform(_ action: ConnectionActionKind) { performAction(action) }
}

/// The account-backed subtitle preference (Android `SubtitlePreferenceControls`):
/// the server keeps it and every new playback ticket reads it.
public enum AccountSubtitleMode: String, CaseIterable, Sendable {
    case auto, on, off

    public var title: String {
        switch self {
        case .auto: "Auto"
        case .on: "On"
        case .off: "Off"
        }
    }
}

/// What the signed-in account may do. The server stays the authority; this
/// only decides which administration entries are shown (Android `AdminPermissions`).
public struct AccountPermissions: Equatable, Sendable {
    public var roles: Set<String>
    public var granted: Set<String>

    public init(roles: Set<String> = [], granted: Set<String> = []) {
        self.roles = roles
        self.granted = granted
    }

    public func allows(_ permission: String) -> Bool { granted.contains(permission) }

    /// The admin role, or every user-management permission.
    public var isAdministrator: Bool {
        roles.contains("admin")
            || ["users:read", "users:create", "users:update", "users:delete", "users:manage_roles"].allSatisfy(allows)
    }

    var managesUsers: Bool {
        ["users:create", "users:update", "users:delete", "users:manage_roles"].contains(where: allows)
    }

    var managesLibraries: Bool {
        ["libraries:create", "libraries:update", "libraries:delete", "libraries:scan"].contains(where: allows)
    }
}

/// The signed-in account as the hub shows it.
public struct AccountOverview: Equatable, Sendable {
    public var username: String
    public var displayName: String?
    public var permissions: AccountPermissions

    public init(username: String, displayName: String? = nil, permissions: AccountPermissions = AccountPermissions()) {
        self.username = username
        self.displayName = displayName
        self.permissions = permissions
    }
}

public enum AccountServiceError: Error, Equatable, Sendable {
    /// This build has no implementation (the default seam).
    case unavailable
    /// The request did not produce a usable answer.
    case failed
}

/// The server-backed account data the hub and App & connection read.
///
/// Seam U4: the account family's JSON DTOs are not decided, so the product
/// app uses `UnavailableAccountService` until a typed implementation over
/// `NativeAuthorityOwner.send(_:)` lands (`api/v1/users/me`,
/// `api/v1/users/me/preferences`). Profile, devices, sessions and
/// administration pages wait on the same decision.
@MainActor
public protocol AccountServiceSource: AnyObject {
    func overview() async throws -> AccountOverview
    /// The saved subtitle mode; nil when the server does not offer the preference.
    func subtitleMode() async throws -> AccountSubtitleMode?
    /// Saves `mode` and returns the mode the server now reports.
    func setSubtitleMode(_ mode: AccountSubtitleMode) async throws -> AccountSubtitleMode?
}

/// The explicit "not in this build" account service.
@MainActor
public final class UnavailableAccountService: AccountServiceSource {
    public init() {}
    public func overview() async throws -> AccountOverview { throw AccountServiceError.unavailable }
    public func subtitleMode() async throws -> AccountSubtitleMode? { throw AccountServiceError.unavailable }
    public func setSubtitleMode(_ mode: AccountSubtitleMode) async throws -> AccountSubtitleMode? {
        throw AccountServiceError.unavailable
    }
}

/// Downloaded library information for the selected library (Android
/// `LibraryFreshness`, as App & connection words it).
public enum SettingsLibraryStatus: Equatable, Sendable {
    case empty
    case syncing
    case fresh(titles: Int)
    case staleOffline
    case seriesIncomplete(completed: Int, expected: Int, syncing: Bool, paused: Bool)
    case needsRepair
    case failed

    public var summary: String {
        switch self {
        case .empty: return "No library information downloaded for this selection."
        case .syncing: return "Downloading library information…"
        case .fresh(let titles): return "\(titles) titles downloaded."
        case .staleOffline:
            return "Offline — downloaded library information remains available. Refresh after reconnecting."
        case .seriesIncomplete(let completed, let expected, let syncing, let paused):
            let next = syncing ? "Download in progress…" : paused ? "Download paused. Refresh to continue."
                : "Refresh to finish downloading."
            return "\(completed) of \(expected) series downloaded. " + next
        case .needsRepair: return "Downloaded library information needs repair. Refresh to try again."
        case .failed: return "Library information could not be refreshed. Try again or open Diagnostics."
        }
    }

    public var showsProgress: Bool {
        switch self {
        case .syncing: return true
        case .seriesIncomplete(_, _, let syncing, _): return syncing
        default: return false
        }
    }
}

/// The client data layer's library cache, as App & connection uses it.
///
/// Seam: the library sync and disk cache are the data-layer slice (report
/// slice 8, after U2 and U4). Until it provides this, the section says the
/// information is not available in this build.
@MainActor
public protocol SettingsLibrarySource: AnyObject {
    var status: SettingsLibraryStatus { get }
    /// A library is selected, so its downloaded information can be cleared.
    var canClearSelected: Bool { get }
    func refresh()
    func clearSelected()
}
