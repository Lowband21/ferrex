import CryptoKit
import Foundation
import Observation
import FerrexFoundation
import FerrexPresentationCore

/// A preference this device keeps for every account, as Android keeps the
/// phone's player orientation (an unscoped device preference).
public struct DevicePreferenceKey<Value: Codable & Sendable>: Sendable {
    public let name: String
    public let defaultValue: Value

    public init(_ name: String, default defaultValue: Value) {
        precondition(SettingsPreferenceName.isValid(name),
                     "Preference names are 1-64 of a-z, 0-9, '.', '-' and '_'")
        self.name = name
        self.defaultValue = defaultValue
    }
}

/// A preference kept per account on one server, as Android keeps the Browse
/// layout choice per origin, server and account.
public struct AccountPreferenceKey<Value: Codable & Sendable>: Sendable {
    public let name: String
    public let defaultValue: Value

    public init(_ name: String, default defaultValue: Value) {
        precondition(SettingsPreferenceName.isValid(name),
                     "Preference names are 1-64 of a-z, 0-9, '.', '-' and '_'")
        self.name = name
        self.defaultValue = defaultValue
    }
}

/// Whose account-scoped preferences these are: one account on one server.
/// Both are Rust's stable identities (`ServerKey` is the connection identity,
/// never a route URL); no token, session or device identifier takes part.
public struct AccountPreferenceScope: Hashable, Sendable {
    public let server: ServerKey
    public let account: AccountKey

    public init(server: ServerKey, account: AccountKey) {
        self.server = server
        self.account = account
    }

    /// The scope of a verified session. The session's epoch is left out, so a
    /// new sign-in to the same account finds its preferences again.
    public init(_ identity: NativeSessionIdentity) {
        self.init(server: identity.server, account: identity.account)
    }

    /// The storage namespace: SHA-256 of the length-framed identities, so no
    /// two scopes share one and neither identity appears in storage.
    var storageDigest: String {
        let framed = [server, account].map { "\($0.utf8.count):\($0)" }.joined()
        return SHA256.hash(data: Data(framed.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

/// Typed local preferences. Device keys ignore the account; account keys are
/// read and written only with the scope they belong to.
@MainActor
public protocol FerrexPreferenceStore: AnyObject {
    func value<Value: Codable & Sendable>(_ key: DevicePreferenceKey<Value>) -> Value
    func set<Value: Codable & Sendable>(_ value: Value, for key: DevicePreferenceKey<Value>)
    func reset<Value: Codable & Sendable>(_ key: DevicePreferenceKey<Value>)
    func value<Value: Codable & Sendable>(_ key: AccountPreferenceKey<Value>, in scope: AccountPreferenceScope) -> Value
    func set<Value: Codable & Sendable>(_ value: Value, for key: AccountPreferenceKey<Value>, in scope: AccountPreferenceScope)
    func reset<Value: Codable & Sendable>(_ key: AccountPreferenceKey<Value>, in scope: AccountPreferenceScope)
    /// Forgets every preference of one account on one server; device
    /// preferences and other accounts are kept.
    func removeAll(in scope: AccountPreferenceScope)
}

/// The keys the Settings slice owns.
public enum SettingsPreferenceKeys {
    /// The player's rotation lock (Android `PhonePlaybackOrientationStore`:
    /// unscoped, locked to landscape until the user changes it).
    public static let playerOrientation = DevicePreferenceKey<PlayerOrientationPreference>(
        "player.orientation", default: PlayerOrientationPreference())
    /// Hiding the card never changes Story enrollment or erases coverage.
    public static let hideStoryOnPause = DevicePreferenceKey<Bool>("player.hide-story-on-pause", default: false)
    /// The next episode begins by itself, as in the desktop app. The pause after
    /// an episode is there either way.
    public static let autoplayNextEpisode = DevicePreferenceKey<Bool>("player.autoplay-next-episode", default: true)
    /// The most bits a second that playback may take of this device's mobile
    /// data. Nil until the user sets it: the original plays there too.
    public static let mobileDataLimit = DevicePreferenceKey<UInt64?>("player.mobile-data-limit", default: nil)
}

/// `FerrexPreferenceStore` on `UserDefaults`, in its own suite. Values are
/// JSON; an unreadable value reads as the key's default. Every write bumps an
/// observed revision, so a view that read a value through this store updates.
///
/// Unlike Android's no-backup files, `UserDefaults` is part of device backups;
/// only non-secret values belong here, and account scopes are stored as
/// digests (`AccountPreferenceScope.storageDigest`).
@MainActor
@Observable
public final class UserDefaultsPreferenceStore: FerrexPreferenceStore {
    /// The product app's suite.
    public nonisolated static let productSuiteName = "ferrex.preferences.v1"
    nonisolated static let keyPrefix = "ferrex.pref.v1."

    private let defaults: UserDefaults
    private var revision: UInt64 = 0

    public init(suiteName: String = UserDefaultsPreferenceStore.productSuiteName) {
        // Keys stay namespaced by `keyPrefix` even if the suite is refused.
        defaults = UserDefaults(suiteName: suiteName) ?? .standard
    }

    nonisolated static func storageKey(device name: String) -> String {
        keyPrefix + "device." + name
    }

    nonisolated static func storagePrefix(account scope: AccountPreferenceScope) -> String {
        keyPrefix + "account." + scope.storageDigest + "."
    }

    public func value<Value: Codable & Sendable>(_ key: DevicePreferenceKey<Value>) -> Value {
        read(Self.storageKey(device: key.name), default: key.defaultValue)
    }

    public func set<Value: Codable & Sendable>(_ value: Value, for key: DevicePreferenceKey<Value>) {
        write(value, Self.storageKey(device: key.name))
    }

    public func reset<Value: Codable & Sendable>(_ key: DevicePreferenceKey<Value>) {
        remove(Self.storageKey(device: key.name))
    }

    public func value<Value: Codable & Sendable>(_ key: AccountPreferenceKey<Value>,
                                                 in scope: AccountPreferenceScope) -> Value {
        read(Self.storagePrefix(account: scope) + key.name, default: key.defaultValue)
    }

    public func set<Value: Codable & Sendable>(_ value: Value, for key: AccountPreferenceKey<Value>,
                                               in scope: AccountPreferenceScope) {
        write(value, Self.storagePrefix(account: scope) + key.name)
    }

    public func reset<Value: Codable & Sendable>(_ key: AccountPreferenceKey<Value>, in scope: AccountPreferenceScope) {
        remove(Self.storagePrefix(account: scope) + key.name)
    }

    public func removeAll(in scope: AccountPreferenceScope) {
        let prefix = Self.storagePrefix(account: scope)
        for key in defaults.dictionaryRepresentation().keys where key.hasPrefix(prefix) {
            defaults.removeObject(forKey: key)
        }
        revision &+= 1
    }

    private func read<Value: Codable & Sendable>(_ storageKey: String, default fallback: Value) -> Value {
        _ = revision
        guard let data = defaults.data(forKey: storageKey),
              let stored = try? JSONDecoder().decode(SettingsStoredPreference<Value>.self, from: data) else {
            return fallback
        }
        return stored.value
    }

    private func write<Value: Codable & Sendable>(_ value: Value, _ storageKey: String) {
        let data: Data
        do {
            data = try JSONEncoder().encode(SettingsStoredPreference(value: value))
        } catch {
            assertionFailure("A preference value could not be encoded: \(error)")
            return
        }
        defaults.set(data, forKey: storageKey)
        revision &+= 1
    }

    private func remove(_ storageKey: String) {
        defaults.removeObject(forKey: storageKey)
        revision &+= 1
    }
}

/// One stored value; the wrapper keeps scalars valid top-level JSON.
private struct SettingsStoredPreference<Value: Codable>: Codable {
    var value: Value
}

enum SettingsPreferenceName {
    static func isValid(_ name: String) -> Bool {
        guard !name.isEmpty, name.utf8.count <= 64 else { return false }
        return name.unicodeScalars.allSatisfy { scalar in
            switch scalar {
            case "a"..."z", "0"..."9", ".", "-", "_": return true
            default: return false
            }
        }
    }
}
