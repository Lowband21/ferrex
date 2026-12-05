import Foundation
import FerrexPresentationCore

/// Where a Browse surface's viewport was (navigation invariant I6): the first
/// visible item's stable key, plus index and offset hints for when it is gone.
public struct BrowseViewport: Hashable, Sendable {
    public let item: String?
    public let index: Int
    public let offset: Int

    public init(item: String?, index: Int, offset: Int = 0) {
        self.item = item
        self.index = max(0, index)
        self.offset = max(0, offset)
    }

    /// The item to scroll to in `keys`: the same item first; when it is gone,
    /// the item now at the index hint (clamped). Nil for an empty surface.
    public func target(in keys: [String]) -> String? {
        guard !keys.isEmpty else { return nil }
        if let item, keys.contains(item) { return item }
        return keys[min(index, keys.count - 1)]
    }

    /// The first visit to another layout carries identity, never offsets from
    /// a different row geometry (Android `CollectionLayoutAnchor.forUnvisitedLayout`).
    public var forUnvisitedLayout: BrowseViewport { BrowseViewport(item: item, index: index, offset: 0) }

    /// The shared navigation's anchor; an item key longer than navigation keeps is dropped.
    public var anchor: ViewportAnchor {
        ViewportAnchor(item: item.flatMap { $0.utf8.count <= Self.maxAnchorItemBytes ? $0 : nil },
                       index: UInt32(clamping: index), offset: UInt32(clamping: offset))
    }

    public init(_ anchor: ViewportAnchor) {
        self.init(item: anchor.item, index: Int(anchor.index), offset: Int(anchor.offset))
    }

    /// Navigation's `MAX_KEY_BYTES`.
    static let maxAnchorItemBytes = 1024
}

/// Browse's retained viewports, keyed per surface: each library, query and
/// layout, Home and Search (Android's phone viewport map). It is bounded like
/// the shell envelope (the newest 32 keys) and never observed by views, so
/// recording a scroll position does not redraw anything.
@MainActor
public final class BrowseViewportRetention {
    /// The shell envelope's `MAX_ANCHORS`.
    public static let capacity = 32
    static let maxKeyBytes = 8192
    static let maxItemBytes = 2048

    private var entries: [String: BrowseViewport] = [:]
    /// Keys, least recently recorded first.
    private var recency: [String] = []
    /// When each key was last recorded, in `mark` ticks.
    private var stamps: [String: UInt64] = [:]
    /// Advances with every record; the store snapshots it at each merge.
    public private(set) var mark: UInt64 = 0

    public init() {}

    /// Whether Browse owns `key` among the shell envelope's viewports; the
    /// others (collections, for one) belong to other slices and pass through.
    public nonisolated static func owns(_ key: String) -> Bool {
        key == "home" || ["library:", "home:", "home-row:", "search:"].contains { key.hasPrefix($0) }
    }

    public func viewport(for key: String) -> BrowseViewport? { entries[key] }

    /// Records the viewport for `key`; keys and items longer than the envelope keeps are refused.
    public func record(_ viewport: BrowseViewport, for key: String) {
        guard !key.trimmingCharacters(in: .whitespaces).isEmpty, key.utf8.count <= Self.maxKeyBytes else { return }
        let item = viewport.item.flatMap { $0.utf8.count <= Self.maxItemBytes && !$0.isEmpty ? $0 : nil }
        entries[key] = BrowseViewport(item: item, index: viewport.index, offset: viewport.offset)
        recency.removeAll { $0 == key }
        recency.append(key)
        mark &+= 1
        stamps[key] = mark
        while recency.count > Self.capacity {
            let dropped = recency.removeFirst()
            entries.removeValue(forKey: dropped)
            stamps.removeValue(forKey: dropped)
        }
    }

    /// Keys recorded after `tick`.
    public func keys(recordedAfter tick: UInt64) -> Set<String> {
        Set(stamps.compactMap { $0.value > tick ? $0.key : nil })
    }

    /// Carries `source`'s item identity to `destination` when that surface has
    /// no viewport of its own yet (a first visit to another layout).
    public func carryIdentity(from source: String, to destination: String) {
        guard entries[destination] == nil, let viewport = entries[source] else { return }
        record(viewport.forUnvisitedLayout, for: destination)
    }

    /// The retained viewports, oldest first, as the shell envelope stores them.
    public var shellViewports: [ShellViewport] {
        recency.compactMap { key in
            entries[key].map { ShellViewport(key: key, itemId: $0.item, index: UInt32(clamping: $0.index),
                                             offset: UInt32(clamping: $0.offset)) }
        }
    }

    /// Adopts a decoded envelope's viewports, oldest first.
    public func adopt(_ viewports: [ShellViewport]) {
        for viewport in viewports {
            record(BrowseViewport(item: viewport.itemId, index: Int(viewport.index), offset: Int(viewport.offset)),
                   for: viewport.key)
        }
    }

    func removeAll() {
        entries.removeAll()
        recency.removeAll()
        stamps.removeAll()
    }
}
