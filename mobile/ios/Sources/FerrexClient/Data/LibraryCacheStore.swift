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

    var message: String {
        switch self {
        case .notAdmitted: "Content access changed during library sync"
        case .invalid(let error): error.message
        }
    }
}

/// The library payload cache of the bound account. It admits one partition at
/// a time (the bound account's), refuses reads and writes for any other, and
/// verifies every answer against its endpoint's root before keeping it.
///
/// Payloads are kept as the server sent them: one blob per fetched answer,
/// holding the versions of the items it carries. A series chunk is kept once
/// for all of its bundles (Android writes the whole chunk under each series).
/// This store keeps them in memory for the session; nothing outlives it.
actor LibraryCacheStore {
    private struct ShelfKey: Hashable {
        let partition: LibraryPartition
        let library: String
        let kind: LibraryPayloadKind
    }

    private struct Entry: Hashable {
        let version: UInt64
        let blob: String
    }

    /// One library's payloads of one kind: item id to its version and blob.
    private struct Shelf {
        var entries: [String: Entry] = [:]
        var blobs: [String: Data] = [:]

        /// Drops blobs no item refers to any more.
        mutating func collect() {
            let referenced = Set(entries.values.map(\.blob))
            blobs = blobs.filter { referenced.contains($0.key) }
        }

        /// Each blob once, with the items it holds, in blob order.
        var groups: [(blob: String, items: [String: UInt64], bytes: Data)] {
            var items: [String: [String: UInt64]] = [:]
            for (id, entry) in entries { items[entry.blob, default: [:]][id] = entry.version }
            return items.keys.sorted().compactMap { blob in
                blobs[blob].map { bytes in (blob: blob, items: items[blob] ?? [:], bytes: bytes) }
            }
        }
    }

    private var admitted: LibraryPartition?
    private var lists: [LibraryPartition: Data] = [:]
    private var shelves: [ShelfKey: Shelf] = [:]
    /// Moves forward on every change to a shelf, so a memoized accessor is
    /// reused only while its shelf is unchanged (Android `payloadGeneration`).
    private var generations: [ShelfKey: UInt64] = [:]
    private var sequence: UInt64 = 0
    private var movieMemo: [ShelfKey: (generation: UInt64, load: LibraryCacheLoad<MovieLibraryAccessor>)] = [:]
    private var seriesMemo: [ShelfKey: (generation: UInt64, load: LibraryCacheLoad<SeriesLibraryAccessor>)] = [:]

    init() {}

    // MARK: Admission

    /// Admits the bound account's partition. Every other partition of the same
    /// account and server (an older grant's) can never be read again and is dropped.
    func admit(_ partition: LibraryPartition) {
        admitted = partition
        drop { $0.server == partition.server && $0.account == partition.account && $0 != partition }
    }

    /// Nothing is admitted until the next bind; payloads stay.
    func revoke() {
        admitted = nil
    }

    /// Removes every partition of `server` (of one account, or of all).
    func purge(server: String, account: String?) {
        let matches: (LibraryPartition) -> Bool = { $0.server == server && (account == nil || $0.account == account) }
        if let admitted, matches(admitted) { self.admitted = nil }
        drop(matches)
    }

    // MARK: Library list

    func libraryList(_ partition: LibraryPartition) -> Data? {
        admitted == partition ? lists[partition] : nil
    }

    func writeLibraryList(_ partition: LibraryPartition, _ bytes: Data) throws {
        guard admitted == partition else { throw LibraryCacheError.notAdmitted }
        lists[partition] = bytes
    }

    /// Drops a cached list that no longer verifies; true when one was there.
    func quarantineLibraryList(_ partition: LibraryPartition, reason: String) -> Bool {
        guard admitted == partition else { return false }
        return lists.removeValue(forKey: partition) != nil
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
        guard admitted == key.partition, let shelf = shelves[key] else { return [:] }
        return shelf.entries.mapValues(\.version)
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
        change(key) { shelf in
            let blob = "batch-\(batchId)"
            shelf.entries[String(batchId)] = Entry(version: version, blob: blob)
            shelf.blobs[blob] = bytes
            shelf.collect()
        }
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
        change(key) { shelf in
            let blob = "chunk-" + UUID().uuidString.lowercased()
            for bundle in parsed {
                shelf.entries[bundle.seriesId] = Entry(version: serverVersions[bundle.seriesId] ?? bundle.version, blob: blob)
            }
            shelf.blobs[blob] = bytes
            shelf.collect()
        }
        return parsed.map(\.seriesId)
    }

    func deleteMovieBatches(_ partition: LibraryPartition, _ library: String, _ batchIds: [UInt32]) {
        delete(ShelfKey(partition: partition, library: library, kind: .movieBatches), batchIds.map(String.init))
    }

    func deleteSeriesBundles(_ partition: LibraryPartition, _ library: String, _ seriesIds: [String]) {
        delete(ShelfKey(partition: partition, library: library, kind: .seriesBundles), seriesIds)
    }

    private func delete(_ key: ShelfKey, _ ids: [String]) {
        guard admitted == key.partition, !ids.isEmpty, shelves[key] != nil else { return }
        change(key) { shelf in
            for id in ids { shelf.entries[id] = nil }
            shelf.collect()
        }
    }

    // MARK: Reads

    /// The library's cached movie batches. A blob that no longer verifies is
    /// quarantined (dropped with its items, so the next sync fetches them again).
    func movies(_ partition: LibraryPartition, _ library: String) -> LibraryCacheLoad<MovieLibraryAccessor> {
        let key = ShelfKey(partition: partition, library: library, kind: .movieBatches)
        guard admitted == partition else { return .empty }
        if let memo = movieMemo[key], memo.generation == generations[key, default: 0] { return memo.load }
        var batches: [ParsedMovieBatch] = []
        var quarantined: [String] = []
        for group in shelves[key]?.groups ?? [] {
            do {
                guard group.items.count == 1, let id = group.items.keys.first, let batchId = UInt32(id) else {
                    throw LibraryWireError.mismatch("Movie batch blob holds \(group.items.count) batches")
                }
                batches += try LibraryWire.movieBatches(group.bytes, library: library, expecting: batchId)
            } catch {
                quarantined.append(group.blob)
            }
        }
        let accessor = batches.isEmpty ? nil : MovieLibraryAccessor(batches)
        if !quarantined.isEmpty {
            quarantine(key, quarantined)
            return .corrupt(message: "\(quarantined.count) cached movie batch file(s) were quarantined and can be rebuilt with Retry.",
                            quarantined: quarantined.count, accessor: accessor)
        }
        var load = LibraryCacheLoad<MovieLibraryAccessor>.empty
        if let accessor { load = .loaded(accessor) }
        movieMemo[key] = (generation: generations[key, default: 0], load: load)
        return load
    }

    /// The library's cached series bundles; unverifiable blobs are quarantined.
    func series(_ partition: LibraryPartition, _ library: String) -> LibraryCacheLoad<SeriesLibraryAccessor> {
        let key = ShelfKey(partition: partition, library: library, kind: .seriesBundles)
        guard admitted == partition else { return .empty }
        if let memo = seriesMemo[key], memo.generation == generations[key, default: 0] { return memo.load }
        var bundles: [ParsedSeriesBundle] = []
        var quarantined: [String] = []
        for group in shelves[key]?.groups ?? [] {
            do {
                bundles += try LibraryWire.seriesBundles(group.bytes, library: library, expecting: Set(group.items.keys))
            } catch {
                quarantined.append(group.blob)
            }
        }
        let accessor = bundles.isEmpty ? nil : SeriesLibraryAccessor(bundles)
        if !quarantined.isEmpty {
            quarantine(key, quarantined)
            return .corrupt(message: "\(quarantined.count) cached series bundle file(s) were quarantined and can be rebuilt with Retry.",
                            quarantined: quarantined.count, accessor: accessor)
        }
        var load = LibraryCacheLoad<SeriesLibraryAccessor>.empty
        if let accessor { load = .loaded(accessor) }
        seriesMemo[key] = (generation: generations[key, default: 0], load: load)
        return load
    }

    /// Verifies one series' bundle read on its own for a detail page. Nothing
    /// is kept: it is not part of the library's sync.
    func verifiedSeries(_ bytes: Data, library: String, seriesId: String) throws -> SeriesLibraryAccessor {
        do { return SeriesLibraryAccessor(try LibraryWire.seriesBundles(bytes, library: library, expecting: [seriesId])) }
        catch let error as LibraryWireError { throw LibraryCacheError.invalid(error) }
    }

    // MARK: Bookkeeping

    private func quarantine(_ key: ShelfKey, _ blobs: [String]) {
        let dropped = Set(blobs)
        change(key) { shelf in
            shelf.entries = shelf.entries.filter { !dropped.contains($0.value.blob) }
            shelf.collect()
        }
    }

    private func change(_ key: ShelfKey, _ update: (inout Shelf) -> Void) {
        var shelf = shelves[key] ?? Shelf()
        update(&shelf)
        shelves[key] = shelf.entries.isEmpty ? nil : shelf
        sequence &+= 1
        generations[key] = sequence
        movieMemo[key] = nil
        seriesMemo[key] = nil
    }

    private func drop(_ matches: (LibraryPartition) -> Bool) {
        lists = lists.filter { !matches($0.key) }
        for key in Set(shelves.keys).union(generations.keys) where matches(key.partition) {
            shelves[key] = nil
            generations[key] = nil
            movieMemo[key] = nil
            seriesMemo[key] = nil
        }
    }
}
