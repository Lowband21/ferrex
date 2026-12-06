import CryptoKit
import Foundation

/// Artwork blobs on disk, for the signed-in account only. It admits one
/// partition at a time (server, account and content-access grant, as the
/// library cache does), refuses reads and writes for any other, and keeps at
/// most `budget` bytes, least recently used evicted first.
///
/// - Layout: `<directory>/v1/<server>/<account>/<grant>/<key>.art` (each a
///   SHA-256 digest), one file per key (image id, category and tier): a
///   4-byte tag, the blob's 64-character token, then the blob as the server
///   sent it. The token lets a cached copy be reused when the manifest names
///   the same blob, and shown when the manifest cannot be read (offline).
/// - Admitting a partition removes every other one: another account's,
///   another server's or an older grant's artwork is never read again.
///   Purging a server or account removes its folder unread.
/// - A file's modification date is its last use (touched on every read), so
///   eviction order survives relaunches. A file that does not parse is deleted.
/// - Without a directory everything lives in memory (tests).
///
/// Nothing touches the disk until the first admission, so building it is inert.
actor ArtworkDiskCache {
    struct Entry: Hashable, Sendable {
        let token: String
        let bytes: Data
    }

    static let tag = Data("FXA1".utf8)

    /// The live cache's folder: purgeable by the system, never backed up.
    static var defaultDirectory: URL {
        URL.cachesDirectory.appending(path: "Ferrex/ArtworkCache", directoryHint: .isDirectory)
    }

    private let root: URL?
    let budget: Int
    private var admitted: LibraryPartition?
    /// Stored bytes and last use of the admitted partition's files, by path.
    private var usage: [String: (bytes: Int, used: UInt64)] = [:]
    /// Files of a cache without a directory, by path.
    private var memoryFiles: [String: Data] = [:]
    private var clock: UInt64 = 0
    private var excludedFromBackup = false

    init(directory: URL?, budget: Int = ArtworkBudget.standard.diskBytes) {
        root = directory?.appending(path: "v1", directoryHint: .isDirectory)
        self.budget = max(budget, 0)
    }

    // MARK: Admission

    /// Admits the signed-in account's partition and removes every other one.
    func admit(_ partition: LibraryPartition) {
        let current = partitionPath(partition)
        remove { !($0 == current || $0.hasPrefix(current + "/") || current.hasPrefix($0 + "/")) }
        if admitted != partition {
            admitted = partition
            loadUsage()
        }
    }

    /// Nothing is admitted until the next admission; files stay.
    func revoke() {
        admitted = nil
        usage = [:]
    }

    /// Removes every partition of `server` (of one account, or of all); the
    /// admitted partition among them is no longer admitted.
    func purge(server: String, account: String?) {
        if let admitted, admitted.server == server, account == nil || admitted.account == account { revoke() }
        var prefix = Self.digest(server)
        if let account { prefix += "/" + Self.digest(account) }
        remove { $0 == prefix || $0.hasPrefix(prefix + "/") }
    }

    // MARK: Entries

    /// The cached blob for `key`, or nil; marks it as just used. A file that
    /// does not parse is deleted.
    func entry(for key: ArtworkKey, in partition: LibraryPartition) -> Entry? {
        guard admitted == partition else { return nil }
        let path = filePath(key, partition)
        guard let file = read(path) else {
            usage[path] = nil
            return nil
        }
        guard let entry = Self.parse(file) else {
            delete(path)
            usage[path] = nil
            return nil
        }
        touch(path, bytes: file.count)
        return entry
    }

    /// Keeps `bytes` as `key`'s blob `token`, evicting the least recently used
    /// others to fit. False, keeping nothing, when the partition is not the
    /// admitted one, the token is not valid, the file alone exceeds the
    /// budget, or it could not be written.
    @discardableResult
    func store(_ bytes: Data, token: String, for key: ArtworkKey, in partition: LibraryPartition) -> Bool {
        guard admitted == partition, ArtworkToken.isValid(token), !bytes.isEmpty else { return false }
        let file = Self.tag + Data(token.utf8) + bytes
        guard file.count <= budget else { return false }
        let path = filePath(key, partition)
        reserve(file.count, for: path)
        guard write(file, to: path) else {
            usage[path] = nil
            return false
        }
        usage[path] = (bytes: file.count, used: tick())
        return true
    }

    /// Forgets `key`'s blob (it no longer decodes).
    func remove(_ key: ArtworkKey, in partition: LibraryPartition) {
        guard admitted == partition else { return }
        let path = filePath(key, partition)
        delete(path)
        usage[path] = nil
    }

    /// Bytes and files kept for the admitted partition (tests and diagnostics).
    func measures() -> (bytes: Int, files: Int) {
        (usage.values.reduce(0) { $0 + $1.bytes }, usage.count)
    }

    // MARK: Budget

    /// Makes room for `bytes` at `path` (which replaces what is there),
    /// evicting other files least recently used first.
    private func reserve(_ bytes: Int, for path: String) {
        var total = usage.filter { $0.key != path }.values.reduce(0) { $0 + $1.bytes } + bytes
        for candidate in usage.filter({ $0.key != path }).sorted(by: { $0.value.used < $1.value.used }).map(\.key)
        where total > budget {
            total -= usage[candidate]?.bytes ?? 0
            delete(candidate)
            usage[candidate] = nil
        }
    }

    /// Reads the admitted partition's files once: their sizes and last use.
    private func loadUsage() {
        usage = [:]
        guard let admitted else { return }
        let folder = partitionPath(admitted)
        guard let root else {
            for (path, data) in memoryFiles where path.hasPrefix(folder + "/") { usage[path] = (bytes: data.count, used: tick()) }
            return
        }
        let manager = FileManager.default
        for name in children(of: folder) where name.hasSuffix(".art") {
            let path = folder + "/" + name
            guard let attributes = try? manager.attributesOfItem(atPath: root.appending(path: path).path),
                  let size = attributes[.size] as? Int else { continue }
            usage[path] = (bytes: size, used: Self.ticks(attributes[.modificationDate] as? Date))
        }
    }

    // MARK: Files

    private static func parse(_ file: Data) -> Entry? {
        let header = tag.count + 64
        guard file.count > header, file.prefix(tag.count) == tag else { return nil }
        let token = String(decoding: file.dropFirst(tag.count).prefix(64), as: UTF8.self)
        guard ArtworkToken.isValid(token) else { return nil }
        return Entry(token: token, bytes: Data(file.dropFirst(header)))
    }

    private func partitionPath(_ partition: LibraryPartition) -> String {
        [Self.digest(partition.server), Self.digest(partition.account), Self.digest(partition.grant)].joined(separator: "/")
    }

    private func filePath(_ key: ArtworkKey, _ partition: LibraryPartition) -> String {
        partitionPath(partition) + "/" + Self.digest(key.cacheKey) + ".art"
    }

    /// Removes every stored folder (server, account or grant) `matches` selects.
    private func remove(_ matches: (String) -> Bool) {
        for path in usage.keys where matches(path) { usage[path] = nil }
        guard let root else {
            memoryFiles = memoryFiles.filter { path, _ in
                let parts = path.split(separator: "/").map(String.init)
                return !(1...3).contains { depth in parts.count > depth && matches(parts.prefix(depth).joined(separator: "/")) }
            }
            return
        }
        for depth in [3, 2, 1] {
            for folder in folders(depth: depth) where matches(folder) {
                try? FileManager.default.removeItem(at: root.appending(path: folder))
            }
        }
    }

    /// Stored folders this many levels below the root.
    private func folders(depth: Int) -> [String] {
        var level = [""]
        for _ in 0..<depth {
            level = level.flatMap { parent in children(of: parent).map { parent.isEmpty ? $0 : parent + "/" + $0 } }
        }
        return level
    }

    private func children(of path: String) -> [String] {
        guard let root else { return [] }
        let url = path.isEmpty ? root : root.appending(path: path)
        return ((try? FileManager.default.contentsOfDirectory(atPath: url.path)) ?? []).filter { !$0.hasPrefix(".") }.sorted()
    }

    private func read(_ path: String) -> Data? {
        guard let root else { return memoryFiles[path] }
        guard let data = try? Data(contentsOf: root.appending(path: path)), !data.isEmpty else { return nil }
        return data
    }

    private func write(_ file: Data, to path: String) -> Bool {
        guard let root else {
            memoryFiles[path] = file
            return true
        }
        let url = root.appending(path: path)
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            if !excludedFromBackup {
                var folder = root
                var values = URLResourceValues()
                values.isExcludedFromBackup = true
                try folder.setResourceValues(values)
                excludedFromBackup = true
            }
            try file.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            return true
        } catch {
            return false
        }
    }

    private func delete(_ path: String) {
        guard let root else {
            memoryFiles[path] = nil
            return
        }
        try? FileManager.default.removeItem(at: root.appending(path: path))
    }

    /// Marks a file as just used, for eviction order across launches.
    private func touch(_ path: String, bytes: Int) {
        usage[path] = (bytes: bytes, used: tick())
        guard let root else { return }
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: root.appending(path: path).path)
    }

    private func tick() -> UInt64 {
        clock = max(clock + 1, Self.ticks(Date()))
        return clock
    }

    /// Millisecond ticks, so uses read back from disk order with this session's.
    private static func ticks(_ date: Date?) -> UInt64 {
        UInt64(max((date ?? .distantPast).timeIntervalSince1970, 0) * 1_000)
    }

    private static func digest(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).prefix(16).map { String(format: "%02x", $0) }.joined()
    }
}
