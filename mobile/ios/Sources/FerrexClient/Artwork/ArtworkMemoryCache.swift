import Foundation

/// Decoded artwork in memory, at most `costLimit` bytes of pixels, least
/// recently used dropped first (exactly, unlike `NSCache`, whose limit is
/// advisory). One entry per key: the largest decode so far, which serves any
/// slot it covers. Main-actor state, so a hit returns without suspending.
@MainActor
final class ArtworkMemoryCache {
    private struct Entry {
        let decoded: ArtworkDecoded
        var used: UInt64
    }

    let costLimit: Int
    private var entries: [ArtworkKey: Entry] = [:]
    private var clock: UInt64 = 0
    private(set) var totalCost = 0

    init(costLimit: Int) {
        self.costLimit = max(costLimit, 0)
    }

    var count: Int { entries.count }

    /// The kept decode of `key` when it covers `target` (or is the source's
    /// full resolution); marks it as just used.
    func image(for key: ArtworkKey, covering target: ArtworkTarget) -> ArtworkDecoded? {
        guard var entry = entries[key], Self.covers(entry.decoded, target) else { return nil }
        clock &+= 1
        entry.used = clock
        entries[key] = entry
        return entry.decoded
    }

    /// Keeps `decoded` for `key` in place of what was kept, unless what was
    /// kept already covers it (two loads of one key for different slots may
    /// finish in either order); then drops the least recently used others
    /// until the total fits. A decode larger than the whole limit is not kept.
    func insert(_ decoded: ArtworkDecoded, for key: ArtworkKey) {
        if var previous = entries[key], Self.covers(previous.decoded, decoded) {
            clock &+= 1
            previous.used = clock
            entries[key] = previous
            return
        }
        if let previous = entries.removeValue(forKey: key) { totalCost -= previous.decoded.cost }
        guard decoded.cost <= costLimit else { return }
        clock &+= 1
        entries[key] = Entry(decoded: decoded, used: clock)
        totalCost += decoded.cost
        while totalCost > costLimit,
              let victim = entries.filter({ $0.key != key }).min(by: { $0.value.used < $1.value.used })?.key {
            remove(victim)
        }
    }

    func remove(_ key: ArtworkKey) {
        if let entry = entries.removeValue(forKey: key) { totalCost -= entry.decoded.cost }
    }

    func removeAll() {
        entries.removeAll()
        totalCost = 0
    }

    /// Whether `decoded` fills a slot of `target` pixels without upscaling
    /// (two pixels of rounding allowed): a cover decode is at least the target
    /// on both axes, unless it is already the source's full resolution.
    nonisolated static func covers(_ decoded: ArtworkDecoded, _ target: ArtworkTarget) -> Bool {
        if decoded.fullResolution { return true }
        return decoded.image.cgImage.width + 2 >= target.width && decoded.image.cgImage.height + 2 >= target.height
    }

    /// Whether `kept` serves every slot `other` serves: the source's full
    /// resolution, or at least as large on both axes.
    nonisolated static func covers(_ kept: ArtworkDecoded, _ other: ArtworkDecoded) -> Bool {
        if kept.fullResolution { return true }
        return !other.fullResolution && kept.image.cgImage.width >= other.image.cgImage.width
            && kept.image.cgImage.height >= other.image.cgImage.height
    }
}
