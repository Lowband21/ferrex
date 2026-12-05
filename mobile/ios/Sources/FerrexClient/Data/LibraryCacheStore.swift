import CryptoKit
import Foundation
import FerrexFoundation

/// Where one account's library payloads belong: the server, the account, and
/// the content-access grant they were read under (Android `ServerCacheScope`
/// with `ContentAccessAuthority.cacheKey`). A new grant is a new partition, so
/// nothing read under one grant is shown under another.
struct LibraryPartition: Hashable, Sendable {
    let server: String
    let account: String
    let grant: String
}

/// A library's movie batches or its series bundles.
enum LibraryPayloadKind: String, Hashable, Sendable, CaseIterable {
    case movieBatches = "movies"
    case seriesBundles = "series"
}

/// What a cache read produced (Android `CacheLoad`).
enum LibraryCacheLoad<Accessor: Sendable>: Sendable {
    case empty
    case loaded(Accessor)
    /// Payloads that no longer verified were quarantined; what remained is still usable.
    case corrupt(message: String, quarantined: Int, accessor: Accessor?)

    var accessor: Accessor? {
        switch self {
        case .empty: nil
        case .loaded(let accessor): accessor
        case .corrupt(_, _, let accessor): accessor
        }
    }
}

enum LibraryCacheError: Error, Hashable, Sendable {
    /// The partition is not the admitted one: the account, server or grant changed.
    case notAdmitted
    /// The answer did not verify; nothing was kept.
    case invalid(LibraryWireError)
    /// The answer alone is larger than the whole cache may hold; nothing was kept.
    case overBudget(bytes: Int, budget: Int)
    /// The payload could not be written; nothing was kept for it.
    case storage(String)

    var message: String {
        switch self {
        case .notAdmitted: "Content access changed during library sync"
        case .invalid(let error): error.message
        case .overBudget(let bytes, let budget):
            "This library payload (\(bytes) bytes) is larger than the library cache allows (\(budget) bytes)."
        case .storage(let reason): "The library cache could not be written: \(reason)"
        }
    }
}

/// How much the library cache keeps.
struct LibraryCacheBudget: Hashable, Sendable {
    /// Bytes of payloads stored (on disk, or in memory without a directory),
    /// across every account and server. The least recently used library is
    /// evicted first; a single answer larger than this is not kept.
    var storageBytes: Int
    /// Bytes of payloads that snapshots kept for reuse may reference. The
    /// least recently used snapshot is dropped first; the latest is always kept.
    var memoryBytes: Int

    static let standard = LibraryCacheBudget(storageBytes: 512 << 20, memoryBytes: 64 << 20)
}

/// The library payload cache. It admits one partition at a time (the bound
/// account's), refuses reads and writes for any other, verifies every answer
/// against its endpoint's root before keeping it, and verifies every payload
/// again before using it.
///
/// - Layout: `<directory>/v1/<server>/<account>/<grant>/` (each a SHA-256
///   digest) holds `libraries.fb` and one folder per library and kind with a
///   `manifest.json` (item id to version and blob) and the blobs as the server
///   sent them. A series chunk is kept once for all its bundles (Android
///   writes the whole chunk under each series). Admitting a partition removes
///   every other; purging a server or account removes its folder unread.
/// - Bounds: `LibraryCacheBudget`. Storage is evicted a whole library at a
///   time, least recently used first, never the library being written.
/// - Corruption: an unreadable manifest drops its library; a missing blob
///   drops its items; a blob that no longer verifies is quarantined (at most
///   four small files are kept). Each is fetched again by the next sync.
/// - Without a directory everything lives in memory for the session.
actor LibraryCacheStore {
    private struct ShelfKey: Hashable {
        let partition: LibraryPartition
        let library: String
        let kind: LibraryPayloadKind
    }

    private struct Entry: Hashable, Codable {
        let version: UInt64
        let blob: String
    }

    /// One library's payloads of one kind.
    private struct Shelf {
        var entries: [String: Entry] = [:]
        /// Blob name to its size in bytes.
        var sizes: [String: Int] = [:]

        var bytes: Int { sizes.values.reduce(0, +) }

        /// Each blob once, with the items it holds, in blob order.
        var groups: [(blob: String, items: [String: UInt64])] {
            var items: [String: [String: UInt64]] = [:]
            for (id, entry) in entries { items[entry.blob, default: [:]][id] = entry.version }
            return items.keys.sorted().map { blob in (blob: blob, items: items[blob] ?? [:]) }
        }
    }

    private struct Manifest: Codable {
        var library: String
        var kind: String
        var entries: [String: Entry]
    }

    private enum Snapshot {
        case movies(LibraryCacheLoad<MovieLibraryAccessor>)
        case series(LibraryCacheLoad<SeriesLibraryAccessor>)
    }

    private struct Memo {
        let generation: UInt64
        let snapshot: Snapshot
        let bytes: Int
        var used: UInt64
    }

    static let quarantineLimit = 4
    static let quarantineFileBytes = 1 << 20

    /// The live cache's folder: purgeable by the system, never backed up.
    static var defaultDirectory: URL {
        URL.cachesDirectory.appending(path: "Ferrex/LibraryCache", directoryHint: .isDirectory)
    }

    private let root: URL?
    let budget: LibraryCacheBudget
    private var admitted: LibraryPartition?
    private var shelves: [ShelfKey: Shelf] = [:]
    /// Blobs and lists of a cache without a directory.
    private var memoryBlobs: [String: Data] = [:]
    /// Stored bytes and last use per library folder (and per list), by path.
    private var usage: [String: (bytes: Int, used: UInt64)] = [:]
    private var usageLoaded = false
    private var memo: [ShelfKey: Memo] = [:]
    /// Moves forward on every change to a shelf, so a memoized snapshot is
    /// reused only while its shelf is unchanged (Android `payloadGeneration`).
    private var generations: [ShelfKey: UInt64] = [:]
    private var clock: UInt64 = 0

    init(directory: URL? = nil, budget: LibraryCacheBudget = .standard) {
        root = directory?.appending(path: "v1", directoryHint: .isDirectory)
        self.budget = budget
    }

    // MARK: Admission

    /// Admits the signed-in account's partition and removes every other one:
    /// one session is signed in at a time, so another account's, another
    /// server's or an older grant's payloads are never read again.
    func admit(_ partition: LibraryPartition) {
        admitted = partition
        let current = partitionPath(partition)
        // Keep the partition, what is inside it, and the folders above it.
        remove { !($0 == current || $0.hasPrefix(current + "/") || current.hasPrefix($0 + "/")) }
    }

    /// Nothing is admitted until the next bind; payloads stay.
    func revoke() {
        admitted = nil
    }

    /// Removes every partition of `server` (of one account, or of all).
    func purge(server: String, account: String?) {
        if let admitted, admitted.server == server, account == nil || admitted.account == account { self.admitted = nil }
        var prefix = Self.digest(server)
        if let account { prefix += "/" + Self.digest(account) }
        remove { $0 == prefix || $0.hasPrefix(prefix + "/") }
    }

    // MARK: Library list

    func libraryList(_ partition: LibraryPartition) -> Data? {
        guard admitted == partition else { return nil }
        let path = listPath(partition)
        guard let bytes = read(path) else { return nil }
        touch(path)
        return bytes
    }

    func writeLibraryList(_ partition: LibraryPartition, _ bytes: Data) throws {
        guard admitted == partition else { throw LibraryCacheError.notAdmitted }
        let path = listPath(partition)
        try reserve(bytes.count, for: path)
        try write(bytes, to: path)
        usage[path] = (bytes: bytes.count, used: tick())
    }

    /// Moves a cached list that no longer verifies aside; true when one was there.
    func quarantineLibraryList(_ partition: LibraryPartition, reason: String) -> Bool {
        guard admitted == partition else { return false }
        let path = listPath(partition)
        guard let bytes = read(path) else { return false }
        quarantine(bytes, partition: partition, name: "libraries")
        delete(path)
        usage[path] = nil
        return true
    }

    // MARK: Versions

    func movieVersions(_ partition: LibraryPartition, _ library: String) -> [UInt32: UInt64] {
        var versions: [UInt32: UInt64] = [:]
        for (id, version) in self.versions(ShelfKey(partition: partition, library: library, kind: .movieBatches)) {
            if let batchId = UInt32(id) { versions[batchId] = version }
        }
        return versions
    }

    func seriesVersions(_ partition: LibraryPartition, _ library: String) -> [String: UInt64] {
        versions(ShelfKey(partition: partition, library: library, kind: .seriesBundles))
    }

    private func versions(_ key: ShelfKey) -> [String: UInt64] {
        guard admitted == key.partition else { return [:] }
        return storedShelf(key).entries.mapValues(\.version)
    }

    // MARK: Writes

    /// Verifies a fetched batch answer and keeps it as `batchId` at the
    /// server's version, else the batch's own (Android: else 0).
    func storeMovieBatch(_ partition: LibraryPartition, _ library: String, batchId: UInt32, serverVersion: UInt64?,
                         bytes: Data) throws {
        let parsed: [ParsedMovieBatch]
        do { parsed = try LibraryWire.movieBatches(bytes, library: library, expecting: batchId) }
        catch let error as LibraryWireError { throw LibraryCacheError.invalid(error) }
        guard admitted == partition else { throw LibraryCacheError.notAdmitted }
        let version = serverVersion ?? parsed.first?.version ?? 0
        let key = ShelfKey(partition: partition, library: library, kind: .movieBatches)
        try keep(bytes, blob: "batch-\(batchId)", items: [String(batchId): version], in: key)
    }

    /// Verifies a fetched chunk against exactly the requested series and keeps
    /// it once for all of them, each at the server's version, else its own.
    /// Returns the series kept, in series order.
    func storeSeriesBundles(_ partition: LibraryPartition, _ library: String, requested: [String],
                            serverVersions: [String: UInt64], bytes: Data) throws -> [String] {
        let parsed: [ParsedSeriesBundle]
        do { parsed = try LibraryWire.requestedSeriesBundles(bytes, library: library, requested: requested) }
        catch let error as LibraryWireError { throw LibraryCacheError.invalid(error) }
        guard admitted == partition else { throw LibraryCacheError.notAdmitted }
        let key = ShelfKey(partition: partition, library: library, kind: .seriesBundles)
        var items: [String: UInt64] = [:]
        for bundle in parsed { items[bundle.seriesId] = serverVersions[bundle.seriesId] ?? bundle.version }
        try keep(bytes, blob: "chunk-" + UUID().uuidString.lowercased(), items: items, in: key)
        return parsed.map(\.seriesId)
    }

    func deleteMovieBatches(_ partition: LibraryPartition, _ library: String, _ batchIds: [UInt32]) {
        drop(batchIds.map(String.init), from: ShelfKey(partition: partition, library: library, kind: .movieBatches))
    }

    func deleteSeriesBundles(_ partition: LibraryPartition, _ library: String, _ seriesIds: [String]) {
        drop(seriesIds, from: ShelfKey(partition: partition, library: library, kind: .seriesBundles))
    }

    /// Verifies one series' bundle read on its own for a detail page. Nothing
    /// is kept: it is not part of the library's sync.
    func verifiedSeries(_ bytes: Data, library: String, seriesId: String) throws -> SeriesLibraryAccessor {
        do { return SeriesLibraryAccessor(try LibraryWire.seriesBundles(bytes, library: library, expecting: [seriesId])) }
        catch let error as LibraryWireError { throw LibraryCacheError.invalid(error) }
    }

    // MARK: Reads

    /// The library's cached movie batches. A blob that is missing or no longer
    /// verifies is dropped with its items (and quarantined), so the next sync
    /// fetches them again.
    func movies(_ partition: LibraryPartition, _ library: String) -> LibraryCacheLoad<MovieLibraryAccessor> {
        let key = ShelfKey(partition: partition, library: library, kind: .movieBatches)
        guard admitted == partition else { return .empty }
        if let snapshot = memoized(key), case .movies(let load) = snapshot { return load }
        var batches: [ParsedMovieBatch] = []
        var dropped: [String] = []
        var corrupt = 0
        for group in storedShelf(key).groups {
            guard let bytes = read(blobPath(key, group.blob)) else {
                dropped.append(group.blob)
                continue
            }
            do {
                guard group.items.count == 1, let id = group.items.keys.first, let batchId = UInt32(id) else {
                    throw LibraryWireError.mismatch("Movie batch blob holds \(group.items.count) batches")
                }
                batches += try LibraryWire.movieBatches(bytes, library: library, expecting: batchId)
            } catch {
                quarantine(bytes, partition: partition, name: "movie-batch-\(group.blob)")
                dropped.append(group.blob)
                corrupt += 1
            }
        }
        let accessor = batches.isEmpty ? nil : MovieLibraryAccessor(batches)
        if !dropped.isEmpty { discard(blobs: dropped, from: key) }
        if corrupt > 0 {
            return .corrupt(message: "\(corrupt) cached movie batch file(s) were quarantined and can be rebuilt with Retry.",
                            quarantined: corrupt, accessor: accessor)
        }
        var load = LibraryCacheLoad<MovieLibraryAccessor>.empty
        if let accessor { load = .loaded(accessor) }
        remember(.movies(load), for: key)
        return load
    }

    /// The library's cached series bundles; missing or unverifiable blobs are dropped.
    func series(_ partition: LibraryPartition, _ library: String) -> LibraryCacheLoad<SeriesLibraryAccessor> {
        let key = ShelfKey(partition: partition, library: library, kind: .seriesBundles)
        guard admitted == partition else { return .empty }
        if let snapshot = memoized(key), case .series(let load) = snapshot { return load }
        var bundles: [ParsedSeriesBundle] = []
        var dropped: [String] = []
        var corrupt = 0
        for group in storedShelf(key).groups {
            guard let bytes = read(blobPath(key, group.blob)) else {
                dropped.append(group.blob)
                continue
            }
            do {
                bundles += try LibraryWire.seriesBundles(bytes, library: library, expecting: Set(group.items.keys))
            } catch {
                quarantine(bytes, partition: partition, name: "series-bundle-\(group.blob)")
                dropped.append(group.blob)
                corrupt += 1
            }
        }
        let accessor = bundles.isEmpty ? nil : SeriesLibraryAccessor(bundles)
        if !dropped.isEmpty { discard(blobs: dropped, from: key) }
        if corrupt > 0 {
            return .corrupt(message: "\(corrupt) cached series bundle file(s) were quarantined and can be rebuilt with Retry.",
                            quarantined: corrupt, accessor: accessor)
        }
        var load = LibraryCacheLoad<SeriesLibraryAccessor>.empty
        if let accessor { load = .loaded(accessor) }
        remember(.series(load), for: key)
        return load
    }

    // MARK: Measures (tests and diagnostics)

    /// Bytes stored and the snapshots kept for reuse.
    func measures() -> (storedBytes: Int, memoizedSnapshots: Int, memoizedBytes: Int) {
        loadUsage()
        return (usage.values.reduce(0) { $0 + $1.bytes }, memo.count, memo.values.reduce(0) { $0 + $1.bytes })
    }

    // MARK: Shelves

    /// The shelf for `key`, read from its manifest the first time. An
    /// unreadable manifest drops the library; entries whose blob is gone are dropped.
    private func storedShelf(_ key: ShelfKey) -> Shelf {
        if let shelf = shelves[key] { return shelf }
        var shelf = Shelf()
        let path = shelfPath(key)
        if let root, let data = read(path + "/manifest.json") {
            if let manifest = try? JSONDecoder().decode(Manifest.self, from: data), manifest.library == key.library,
               manifest.kind == key.kind.rawValue {
                for (id, entry) in manifest.entries {
                    let url = root.appending(path: blobPath(key, entry.blob))
                    guard let size = (try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? Int,
                          size > 0 else { continue }
                    shelf.entries[id] = entry
                    shelf.sizes[entry.blob] = size
                }
                if shelf.entries.count != manifest.entries.count { try? persist(shelf, key) }
                // A blob written before an interrupted manifest write is not referenced.
                for name in children(of: path) where name.hasSuffix(".fb")
                    && shelf.sizes[String(name.dropLast(3))] == nil {
                    delete(path + "/" + name)
                }
            } else {
                delete(path)
                usage[path] = nil
            }
        }
        shelves[key] = shelf
        return shelf
    }

    private func keep(_ bytes: Data, blob: String, items: [String: UInt64], in key: ShelfKey) throws {
        var shelf = storedShelf(key)
        // The blobs these items leave and that nothing else refers to are replaced.
        var next = shelf
        for (id, version) in items { next.entries[id] = Entry(version: version, blob: blob) }
        let referenced = Set(next.entries.values.map(\.blob))
        let released = next.sizes.keys.filter { !referenced.contains($0) && $0 != blob }
        for name in released { next.sizes[name] = nil }
        next.sizes[blob] = bytes.count
        let path = shelfPath(key)
        try reserve(next.bytes, for: path)
        do {
            try write(bytes, to: blobPath(key, blob))
            try persist(next, key)
        } catch let error as LibraryCacheError {
            throw error
        } catch {
            throw LibraryCacheError.storage(error.localizedDescription)
        }
        for name in released { delete(blobPath(key, name)) }
        shelf = next
        shelves[key] = shelf
        usage[path] = (bytes: shelf.bytes, used: tick())
        changed(key)
    }

    private func drop(_ ids: [String], from key: ShelfKey) {
        guard admitted == key.partition, !ids.isEmpty else { return }
        var shelf = storedShelf(key)
        guard ids.contains(where: { shelf.entries[$0] != nil }) else { return }
        for id in ids { shelf.entries[id] = nil }
        release(&shelf, key)
    }

    /// Drops the items of these blobs (missing or unverifiable).
    private func discard(blobs: [String], from key: ShelfKey) {
        var shelf = storedShelf(key)
        let gone = Set(blobs)
        shelf.entries = shelf.entries.filter { !gone.contains($0.value.blob) }
        release(&shelf, key)
    }

    /// Persists `shelf` and deletes the blobs it no longer refers to.
    private func release(_ shelf: inout Shelf, _ key: ShelfKey) {
        let referenced = Set(shelf.entries.values.map(\.blob))
        for name in shelf.sizes.keys where !referenced.contains(name) {
            shelf.sizes[name] = nil
            delete(blobPath(key, name))
        }
        let path = shelfPath(key)
        if shelf.entries.isEmpty {
            delete(path)
            usage[path] = nil
        } else {
            try? persist(shelf, key)
            usage[path] = (bytes: shelf.bytes, used: usage[path]?.used ?? tick())
        }
        shelves[key] = shelf
        changed(key)
    }

    private func persist(_ shelf: Shelf, _ key: ShelfKey) throws {
        guard root != nil else { return }
        let manifest = Manifest(library: key.library, kind: key.kind.rawValue, entries: shelf.entries)
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        try write(encoder.encode(manifest), to: shelfPath(key) + "/manifest.json")
    }

    private func changed(_ key: ShelfKey) {
        generations[key] = tick()
        memo[key] = nil
    }

    // MARK: Budget

    /// Makes room for `bytes` at `path` (which replaces what is there),
    /// evicting other libraries least recently used first.
    private func reserve(_ bytes: Int, for path: String) throws {
        guard bytes <= budget.storageBytes else {
            throw LibraryCacheError.overBudget(bytes: bytes, budget: budget.storageBytes)
        }
        loadUsage()
        var total = usage.filter { $0.key != path }.values.reduce(0) { $0 + $1.bytes } + bytes
        let candidates = usage.filter { $0.key != path }.sorted { $0.value.used < $1.value.used }.map(\.key)
        for candidate in candidates where total > budget.storageBytes {
            total -= usage[candidate]?.bytes ?? 0
            evict(candidate)
        }
    }

    /// Removes one library folder (or list) and forgets what was read from it.
    private func evict(_ path: String) {
        delete(path)
        usage[path] = nil
        for key in Array(shelves.keys) where shelfPath(key) == path {
            shelves[key] = nil
            changed(key)
        }
    }

    /// Removes every stored path `matches` selects, with what was read from it.
    private func remove(_ matches: (String) -> Bool) {
        loadUsage()
        for path in usage.keys where matches(path) { usage[path] = nil }
        for key in Array(shelves.keys) where matches(shelfPath(key)) {
            shelves[key] = nil
            changed(key)
        }
        for key in Array(memo.keys) where matches(shelfPath(key)) { memo[key] = nil }
        if let root {
            // Partition folders (and so their quarantine) go with their server or account.
            for folder in folders(depth: 3) where matches(folder) {
                try? FileManager.default.removeItem(at: root.appending(path: folder))
            }
            for folder in folders(depth: 2) where matches(folder) {
                try? FileManager.default.removeItem(at: root.appending(path: folder))
            }
            for folder in folders(depth: 1) where matches(folder) {
                try? FileManager.default.removeItem(at: root.appending(path: folder))
            }
        } else {
            memoryBlobs = memoryBlobs.filter { !matches($0.key) }
        }
    }

    /// Reads what is stored once: every library folder's bytes and last use.
    private func loadUsage() {
        guard !usageLoaded else { return }
        usageLoaded = true
        guard let root else { return }
        let manager = FileManager.default
        for partition in folders(depth: 3) {
            let list = partition + "/libraries.fb"
            if let attributes = try? manager.attributesOfItem(atPath: root.appending(path: list).path),
               let size = attributes[.size] as? Int {
                usage[list] = (bytes: size, used: Self.ticks(attributes[.modificationDate] as? Date))
            }
            for library in children(of: partition) where library != "quarantine" {
                for kind in children(of: partition + "/" + library) {
                    let path = partition + "/" + library + "/" + kind
                    var bytes = 0
                    var newest: Date?
                    // Payload bytes count against the budget; the manifest's
                    // date (touched on every use) orders eviction.
                    for name in children(of: path) {
                        guard let attributes = try? manager.attributesOfItem(atPath: root.appending(path: path + "/" + name).path)
                        else { continue }
                        if name.hasSuffix(".fb") { bytes += attributes[.size] as? Int ?? 0 }
                        if let date = attributes[.modificationDate] as? Date, newest.map({ date > $0 }) ?? true { newest = date }
                    }
                    if bytes > 0 { usage[path] = (bytes: bytes, used: Self.ticks(newest)) }
                }
            }
        }
    }

    /// Stored folders this many levels below the root (server, account, grant).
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

    // MARK: Memory

    private func memoized(_ key: ShelfKey) -> Snapshot? {
        guard var entry = memo[key], entry.generation == generations[key, default: 0] else { return nil }
        entry.used = tick()
        memo[key] = entry
        touch(shelfPath(key))
        return entry.snapshot
    }

    /// Keeps a snapshot for reuse, dropping the least recently used others
    /// while the snapshots reference more than the memory budget.
    private func remember(_ snapshot: Snapshot, for key: ShelfKey) {
        memo[key] = Memo(generation: generations[key, default: 0], snapshot: snapshot, bytes: storedShelf(key).bytes, used: tick())
        touch(shelfPath(key))
        var total = memo.values.reduce(0) { $0 + $1.bytes }
        for candidate in memo.filter({ $0.key != key }).sorted(by: { $0.value.used < $1.value.used }).map(\.key)
        where total > budget.memoryBytes {
            total -= memo[candidate]?.bytes ?? 0
            memo[candidate] = nil
        }
    }

    // MARK: Files

    private func partitionPath(_ partition: LibraryPartition) -> String {
        [Self.digest(partition.server), Self.digest(partition.account), Self.digest(partition.grant)].joined(separator: "/")
    }

    private func listPath(_ partition: LibraryPartition) -> String {
        partitionPath(partition) + "/libraries.fb"
    }

    private func shelfPath(_ key: ShelfKey) -> String {
        partitionPath(key.partition) + "/" + Self.digest(key.library) + "/" + key.kind.rawValue
    }

    private func blobPath(_ key: ShelfKey, _ blob: String) -> String {
        shelfPath(key) + "/" + blob + ".fb"
    }

    private func read(_ path: String) -> Data? {
        guard let root else { return memoryBlobs[path] }
        let url = root.appending(path: path)
        guard let data = try? Data(contentsOf: url, options: .mappedIfSafe), !data.isEmpty else { return nil }
        return data
    }

    private func write(_ bytes: Data, to path: String) throws {
        guard let root else {
            memoryBlobs[path] = bytes
            return
        }
        let url = root.appending(path: path)
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try excludeFromBackup(root)
            try bytes.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        } catch {
            throw LibraryCacheError.storage(error.localizedDescription)
        }
    }

    private func delete(_ path: String) {
        guard let root else {
            memoryBlobs = memoryBlobs.filter { $0.key != path && !$0.key.hasPrefix(path + "/") }
            return
        }
        try? FileManager.default.removeItem(at: root.appending(path: path))
    }

    /// Marks a library folder (or a list) as just used, for eviction order
    /// across launches.
    private func touch(_ path: String) {
        guard usage[path] != nil else { return }
        usage[path]?.used = tick()
        guard let root else { return }
        let file = path.hasSuffix(".fb") ? path : path + "/manifest.json"
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: root.appending(path: file).path)
    }

    /// Keeps a small sample of what failed to verify, for diagnostics.
    private func quarantine(_ bytes: Data, partition: LibraryPartition, name: String) {
        guard let root, bytes.count <= Self.quarantineFileBytes else { return }
        let folder = partitionPath(partition) + "/quarantine"
        let stamp = Int(Date().timeIntervalSince1970 * 1_000)
        try? write(bytes, to: folder + "/\(stamp)-\(name).fb")
        let kept = children(of: folder)
        for old in kept.prefix(max(kept.count - Self.quarantineLimit, 0)) {
            try? FileManager.default.removeItem(at: root.appending(path: folder + "/" + old))
        }
    }

    private var excludedFromBackup = false

    private func excludeFromBackup(_ url: URL) throws {
        guard !excludedFromBackup else { return }
        var folder = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        excludedFromBackup = true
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
