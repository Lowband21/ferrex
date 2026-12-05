// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import CryptoKit

/// A host cache capability, bound to the shared controller's verified authority.
/// Call activate from AuthorityRestored and revoke on AuthorityLost/background.
/// This does not grant authority or replace the shared rules' lease validation.
public actor ScopedContentCache {
    public struct Scope: Codable, Hashable, Sendable {
        public let server: String
        public let account: String
        public let contentAccess: String
        public init(server: String, account: String, contentAccess: String) {
            self.server = server; self.account = account; self.contentAccess = contentAccess
        }
    }
    public struct Permit: Equatable, Sendable {
        fileprivate let id: UUID
        fileprivate let scope: Scope
        fileprivate let untilUS: UInt64
        fileprivate let lifetime: NativeResourceLifetime?
        public static func == (lhs: Permit, rhs: Permit) -> Bool { lhs.id == rhs.id }
    }
    public enum Failure: Error { case unavailable, invalidFile }
    private let directory: URL
    private let now: @Sendable () -> UInt64
    private var active: Permit?

    public init(directory: URL, now: @escaping @Sendable () -> UInt64 = { HostClock.sample().continuousUS }) {
        self.directory = directory
        self.now = now
    }
    public func activate(scope: Scope, validUntilContinuousUS: UInt64, lifetime: NativeResourceLifetime? = nil) -> Permit {
        let permit = Permit(id: UUID(), scope: scope, untilUS: validUntilContinuousUS, lifetime: lifetime)
        active = permit
        return permit
    }
    public func revoke() { active = nil }

    private static func digest(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }
    /// Server, then account, then the exact scope: Reset connection and Clear
    /// cache can remove one server's or one account's entries without reading them.
    private func folder(server: String, account: String? = nil) -> URL {
        let root = directory.appendingPathComponent(Self.digest(Data(server.utf8)), isDirectory: true)
        guard let account else { return root }
        return root.appendingPathComponent(Self.digest(Data(account.utf8)), isDirectory: true)
    }
    private func path(_ name: String, permit: Permit) throws -> URL {
        guard active == permit, now() < permit.untilUS, permit.lifetime?.isCurrent ?? true else {
            throw Failure.unavailable
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        let partition = Self.digest(try encoder.encode(permit.scope))
        let file = Self.digest(Data(name.utf8))
        return folder(server: permit.scope.server, account: permit.scope.account)
            .appendingPathComponent(partition, isDirectory: true).appendingPathComponent(file)
    }

    /// Removes every entry for `server`, or only `account`'s on it. A permit
    /// stays active; its entries simply read as misses afterwards.
    public func purge(server: String, account: String? = nil) throws {
        do { try FileManager.default.removeItem(at: folder(server: server, account: account)) }
        catch let error as NSError where error.domain == NSCocoaErrorDomain && error.code == NSFileNoSuchFileError {}
    }
    public func read(_ name: String, permit: Permit) throws -> Data? {
        let url = try path(name, permit: permit)
        // Missing alone is a cache miss; protection/corruption errors propagate.
        do {
            let bytes = try Data(contentsOf: url)
            _ = try path(name, permit: permit) // a slow protected-file read may cross expiry
            return bytes
        }
        catch let error as NSError where error.domain == NSCocoaErrorDomain && error.code == NSFileReadNoSuchFileError {
            return nil
        }
    }
    public func write(_ bytes: Data, name: String, permit: Permit) throws {
        let url = try path(name, permit: permit)
        let folder = url.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var resources = URLResourceValues()
        resources.isExcludedFromBackup = true
        var mutableFolder = folder
        try mutableFolder.setResourceValues(resources)
        try bytes.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }
}
#endif
