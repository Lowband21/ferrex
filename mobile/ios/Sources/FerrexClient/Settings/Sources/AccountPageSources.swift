import Foundation

// Server-backed account and administration pages (Android
// `PhoneAccountWorkspace`), as typed sources. The shared bridge validates
// server answers before the models can use them.

/// Why a page request did not succeed.
public enum AccountPageError: Error, Equatable, Sendable {
    /// Nothing changed: the server refused it (for example a wrong current
    /// password), with what it said about that. The words can name people and
    /// libraries, so they are for the screen and never for a log.
    case refused(String? = nil)
    /// No usable answer arrived; the change may or may not have happened.
    case uncertain
    case failed
}

// MARK: Profile (ACCT-02)

public struct AccountProfile: Equatable, Sendable {
    public var username: String
    public var displayName: String
    /// Password sign-in works, but no PIN is set up for this device.
    public var requiresPinSetup: Bool

    public init(username: String, displayName: String, requiresPinSetup: Bool = false) {
        self.username = username
        self.displayName = displayName
        self.requiresPinSetup = requiresPinSetup
    }
}

/// A password change, held in memory for one save only.
public struct AccountPasswordChange: Equatable, Sendable {
    public let current: String
    public let new: String

    public init(current: String, new: String) {
        self.current = current
        self.new = new
    }
}

public enum AccountProfileSaveResult: Equatable, Sendable {
    /// Saved; the profile the server now holds.
    case saved(AccountProfile)
    /// The password changed, which signs out every session.
    case passwordChanged
}

@MainActor
public protocol AccountProfileSource: AnyObject {
    func profile() async throws -> AccountProfile
    func save(displayName: String, password: AccountPasswordChange?) async throws -> AccountProfileSaveResult
}

// MARK: Devices (ACCT-03)

public struct AccountDevice: Identifiable, Equatable, Sendable {
    /// The server's device-session id (`NativeSessionIdentity.deviceSessionID`
    /// for this iPhone).
    public let id: String
    public var name: String
    /// The platform the device reported (`ios`, `android`, ...).
    public var platform: String?
    public var revoked: Bool
    public var pinConfigured: Bool
    public var lastActivity: Date?
    public var lastSeen: Date?
    /// The account trusts the device (remembered sign-in).
    public var remembered: Bool

    public init(id: String, name: String, platform: String? = nil, revoked: Bool = false, pinConfigured: Bool = false,
                lastActivity: Date? = nil, lastSeen: Date? = nil, remembered: Bool = false) {
        self.id = id
        self.name = name
        self.platform = platform
        self.revoked = revoked
        self.pinConfigured = pinConfigured
        self.lastActivity = lastActivity
        self.lastSeen = lastSeen
        self.remembered = remembered
    }
}

@MainActor
public protocol AccountDevicesSource: AnyObject {
    func devices() async throws -> [AccountDevice]
    func rename(device id: String, to name: String) async throws
    /// Ends access, keeping the registration and its name.
    func removeAccess(device id: String) async throws
    /// Forgets the account's remembered trust on the device and ends its sessions there.
    func forgetTrust(device id: String) async throws
    /// Removes the registration and releases its name, including when already revoked.
    func removeDevice(device id: String) async throws
}

// MARK: Sessions (ACCT-04)

public struct AccountSignIn: Identifiable, Equatable, Sendable {
    public let id: String
    public var deviceName: String?
    public var lastActive: Date
    public var ipAddress: String?

    public init(id: String, deviceName: String? = nil, lastActive: Date, ipAddress: String? = nil) {
        self.id = id
        self.deviceName = deviceName
        self.lastActive = lastActive
        self.ipAddress = ipAddress
    }
}

@MainActor
public protocol AccountSignInsSource: AnyObject {
    func signIns() async throws -> [AccountSignIn]
    func signOut(signIn id: String) async throws
}

// MARK: Administration (ADM, read-only until the admin DTOs are decided)

public struct AdministrationUser: Identifiable, Equatable, Sendable {
    public let id: String
    public var username: String
    public var displayName: String
    public var roles: [String]
    public var isActive: Bool

    public init(id: String, username: String, displayName: String = "", roles: [String] = [], isActive: Bool = true) {
        self.id = id
        self.username = username
        self.displayName = displayName
        self.roles = roles
        self.isActive = isActive
    }
}

public struct AdministrationRole: Identifiable, Equatable, Sendable {
    public let id: String
    public var name: String
    public var summary: String?
    public var permissions: [String]

    public init(id: String, name: String, summary: String? = nil, permissions: [String] = []) {
        self.id = id
        self.name = name
        self.summary = summary
        self.permissions = permissions
    }
}

public struct AdministrationLibrary: Identifiable, Equatable, Sendable {
    public let id: String
    public var name: String
    /// The library type as the server names it (`movies`, `series`, ...).
    public var kind: String
    public var enabled: Bool

    public init(id: String, name: String, kind: String, enabled: Bool = true) {
        self.id = id
        self.name = name
        self.kind = kind
        self.enabled = enabled
    }
}

/// Lists exposed by the account hub. A live source also provides an editor
/// with fresh permissions scoped to the current login.
@MainActor
public protocol AdministrationSource: AnyObject {
    func users() async throws -> [AdministrationUser]
    func roles() async throws -> [AdministrationRole]
    func libraries() async throws -> [AdministrationLibrary]
}
