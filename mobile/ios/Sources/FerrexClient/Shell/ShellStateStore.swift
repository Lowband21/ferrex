import Foundation
import CryptoKit
import FerrexPresentationCore

/// Who stored shell state belongs to: one account on one server.
public struct ShellStoreScope: Hashable, Sendable {
    public let server: ServerKey
    public let account: AccountKey

    public init(server: ServerKey, account: AccountKey) {
        self.server = server
        self.account = account
    }
}

/// What the shell stores for a scope.
public enum ShellStoreSlot: String, CaseIterable, Sendable {
    /// The navigation controller's stored stack (`NavEffect.persist` bytes, I5).
    case navigation
    /// Login and server binding of these exact navigation bytes. The UI
    /// envelope can be missing or unreadable without losing this binding.
    case navigationBinding
    /// The phone shell envelope (`shellEnvelopeEncode` bytes): library and search
    /// state, viewports and the host route of each stored frame.
    case envelope
}

extension ShellAccountScope {
    /// The navigation controller binds by account and server key. Bind its
    /// bytes to this login and server UUID too, independently of the optional
    /// envelope. A torn pair starts at Home.
    func navigationBinding(_ navigation: Data) -> Data {
        var input = Data()
        var fields = [authority.server, authority.account, serverID, loginGeneration.value, fullAccess ? "full" : "playback"]
        if let deviceID, let deviceSessionID {
            fields += [deviceID.uuidString, deviceSessionID.uuidString]
        }
        for part in fields {
            input.append(contentsOf: "\(part.utf8.count):\(part)".utf8)
        }
        input.append(navigation)
        return Data(SHA256.hash(data: input))
    }
}

/// Where the shell keeps its restore state. Non-secret UI state, written at
/// every navigation change, so never the Keychain. Reads and writes are small
/// (Rust bounds the envelope at 64 KiB; the file store accepts up to 128 KiB so
/// a stored stack is never cut) and synchronous on the main actor, in step order.
@MainActor
public protocol ShellStateStore: AnyObject {
    /// The bytes stored for `slot` in `scope`, or nil when nothing readable is stored.
    func read(_ slot: ShellStoreSlot, scope: ShellStoreScope) -> Data?
    /// Replaces what `scope` stores for `slot`; nil or empty bytes remove it.
    func write(_ bytes: Data?, slot: ShellStoreSlot, scope: ShellStoreScope)
}

/// Shell state as files: one folder per account and server, named by a SHA-256
/// of the pair (so neither appears on disk), one file per slot, replaced
/// atomically and readable after first unlock. The folder is excluded from
/// backups: like Android's saved state, it belongs to this install. Nothing is
/// touched until the first read or write.
@MainActor
public final class FileShellStateStore: ShellStateStore {
    /// Larger files are neither written nor read.
    public static let maximumBytes = 128 * 1024

    public let directory: URL
    /// The last write or removal that failed; restore is a convenience, so a
    /// failure only leaves the previous state (or none) in place.
    public private(set) var lastFailure: (any Error)?
    /// Folders already created and excluded from backup in this process.
    private var prepared: Set<String> = []

    public init(directory: URL) {
        self.directory = directory
    }

    /// Application Support/Ferrex/ShellState.
    public convenience init() {
        self.init(directory: URL.applicationSupportDirectory.appending(path: "Ferrex/ShellState", directoryHint: .isDirectory))
    }

    public func read(_ slot: ShellStoreSlot, scope: ShellStoreScope) -> Data? {
        let file = url(slot, scope)
        guard let size = try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= Self.maximumBytes,
              let bytes = try? Data(contentsOf: file), !bytes.isEmpty, bytes.count <= Self.maximumBytes else {
            return nil
        }
        return bytes
    }

    public func write(_ bytes: Data?, slot: ShellStoreSlot, scope: ShellStoreScope) {
        let file = url(slot, scope)
        do {
            if let bytes, !bytes.isEmpty, bytes.count <= Self.maximumBytes {
                let folder = file.deletingLastPathComponent()
                if !prepared.contains(folder.path(percentEncoded: false)) {
                    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                    excludeFromBackup()
                    prepared.insert(folder.path(percentEncoded: false))
                }
                try bytes.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            } else if FileManager.default.fileExists(atPath: file.path(percentEncoded: false)) {
                // An oversize value cannot be stored; an older one must not be restored instead.
                try FileManager.default.removeItem(at: file)
            }
            if bytes == nil { prepared.remove(file.deletingLastPathComponent().path(percentEncoded: false)) }
            lastFailure = nil
        } catch {
            lastFailure = error
        }
    }

    func url(_ slot: ShellStoreSlot, _ scope: ShellStoreScope) -> URL {
        directory.appending(path: Self.folder(scope), directoryHint: .isDirectory)
            .appending(path: slot.rawValue + ".bin", directoryHint: .notDirectory)
    }

    /// The scope's folder name: SHA-256 of the length-prefixed server and the account.
    static func folder(_ scope: ShellStoreScope) -> String {
        let key = "\(scope.server.utf8.count):\(scope.server)\(scope.account)"
        return SHA256.hash(data: Data(key.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    private func excludeFromBackup() {
        var root = directory
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? root.setResourceValues(values)
    }
}
