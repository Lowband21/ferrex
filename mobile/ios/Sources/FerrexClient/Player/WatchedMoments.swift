import Foundation

/// What a picture is like, from 96 by 72 points of it. That is enough to leave out title cards and cuts, and to tell
/// one scene from another.
struct MomentLook: Sendable {
    static let width = 96
    static let height = 72
    /// Two shots of the same thing differ by less, two sides of a cut by more.
    private static let sameShot: Float = 24

    /// The mean red, green and blue of eight by six parts.
    let parts: [Float]
    /// How much there is to see from one point to the next.
    let detail: Float
    /// It shows something, be it a face in the dark, and is no card: words have no surface, and leave the edges black.
    let visible: Bool
    /// Next to nothing shows.
    let dark: Bool

    /// `points`: red, green, blue and an unused byte for each.
    init?(points: [UInt8]) {
        let width = Self.width, height = Self.height, count = width * height
        guard points.count == count * 4 else { return nil }
        var parts = [Float](repeating: 0, count: 8 * 6 * 3)
        var bright = 0, edge = 0, solid = 0, lit = 0, change = 0
        /// For each column how many rows up to here have three points of a middle tone in a row that end in it.
        var rows = [Int](repeating: 0, count: width)
        func apart(_ one: Int, _ other: Int) -> Int {
            (0..<3).reduce(0) { max($0, abs(Int(points[one + $1]) - Int(points[other + $1]))) }
        }
        for y in 0..<height {
            var run = 0
            for x in 0..<width {
                let at = (y * width + x) * 4
                let red = Int(points[at]), green = Int(points[at + 1]), blue = Int(points[at + 2])
                let part = (y / 12 * 8 + x / 12) * 3
                parts[part] += Float(red) / 144
                parts[part + 1] += Float(green) / 144
                parts[part + 2] += Float(blue) / 144
                let tone = red + 2 * green + blue
                if tone > 4 * 26 {
                    bright += 1
                    if x < 19 || x >= width - 19 || y < 14 || y >= height - 14 { edge += 1 }
                }
                run = (4 * 42...4 * 224).contains(tone) ? run + 1 : 0
                rows[x] = run >= 3 ? rows[x] + 1 : 0
                if rows[x] >= 3 { solid += 1 }
                if 299 * red + 587 * green + 114 * blue >= 42_000 { lit += 1 }
                if x > 0, y > 0 { change += apart(at, at - 4) + apart(at, at - width * 4) }
            }
        }
        self.parts = parts
        detail = Float(change) / Float(2 * count)
        let all = Double(count)
        visible = Double(bright) > all * 0.14
            && (Double(solid) > all * 0.04 || Double(bright) > all / 3 && Double(edge) > all * 0.06)
        dark = Double(lit) < all * 0.02
    }

    /// Of 255, on average.
    func difference(from other: Self) -> Float {
        zip(parts, other.parts).reduce(0) { $0 + abs($1.0 - $1.1) } / Float(parts.count)
    }

    func isSameShot(as other: Self) -> Bool {
        visible && other.visible && difference(from: other) < Self.sameShot
    }
}

/// One picture that was on the screen in this sitting, and how much played on from there.
struct WatchedMoment: Equatable, Identifiable, Sendable, CustomDebugStringConvertible {
    var debugDescription: String { "WatchedMoment" }
    let positionMS: UInt64
    let lengthMS: UInt64
    /// A JPEG. It stays in memory and goes with the player.
    let picture: Data
    let aspect: Double
    var id: UInt64 { positionMS }
}

/// A stretch of a film that belongs to its opening, its credits or a recap.
struct WatchedAside: Equatable, Sendable {
    let startMS: UInt64
    let endMS: UInt64
}

/// What played in this sitting, and a bounded number of its pictures. Nothing here was not on the screen.
struct WatchedReel: Sendable {
    struct Take: Sendable {
        let positionMS: UInt64
        let look: MomentLook
        let picture: Data
        let aspect: Double
    }

    /// Longer than that no excerpt gets.
    static let excerptMS: UInt64 = 6_000
    /// The last shot may come close to the end of the film.
    static let shortestMS: UInt64 = 4_000
    static let capacity = 36
    /// A shot with more detail has something to see in every film. With less than `plain` it is a wall, a sky or a fade.
    static let rich: Float = 3
    static let plain: Float = 1.2

    private(set) var takes: [Take] = []
    /// In the order of the film. They neither meet nor overlap.
    private(set) var spans: [ClosedRange<UInt64>] = []
    private var last: (positionMS: UInt64, seconds: Double)?
    private var current: ClosedRange<UInt64>?

    // MARK: What played

    /// The film is at `positionMS`, at `seconds` of a clock that never stops. A jump begins another stretch.
    mutating func played(at positionMS: UInt64, seconds: Double, rate: Double) {
        defer { last = (positionMS, seconds) }
        if let last, let span = current, positionMS >= last.positionMS {
            let step = Double(positionMS - last.positionMS), elapsed = seconds - last.seconds
            // After a pause, or a wait for data, it goes on from the same place.
            if step < 1_500 || elapsed < 5 && abs(step - elapsed * 1_000 * rate) < 900 {
                current = span.lowerBound...max(span.upperBound, positionMS)
                return
            }
        }
        interrupted()
        current = positionMS...positionMS
    }

    private mutating func interrupted() {
        last = nil
        guard let span = current else { return }
        current = nil
        guard span.lowerBound < span.upperBound else { return }
        var joined = span
        spans.removeAll { other in
            guard other.lowerBound <= joined.upperBound, joined.lowerBound <= other.upperBound else { return false }
            joined = min(other.lowerBound, joined.lowerBound)...max(other.upperBound, joined.upperBound)
            return true
        }
        spans.insert(joined, at: spans.firstIndex { $0.lowerBound > joined.lowerBound } ?? spans.count)
    }

    /// It played to its end, a moment after the last look at its clock.
    mutating func ended(durationMS: UInt64?) {
        if let durationMS, let span = current, durationMS >= span.upperBound, durationMS - span.upperBound < 2_500 {
            current = span.lowerBound...durationMS
        }
        interrupted()
    }

    private func played(from positionMS: UInt64) -> UInt64 {
        let span = (spans + [current].compactMap { $0 }).filter { $0.contains(positionMS) }.map(\.upperBound).max()
        return (span ?? positionMS) - positionMS
    }

    // MARK: Pictures

    /// Whether another picture is worth its while here. They come closer together near the end, where the last clear
    /// shot is.
    func wants(_ positionMS: UInt64, durationMS: UInt64?) -> Bool {
        let near = durationMS.map { $0 < positionMS + 240_000 } ?? false
        let spacing = near ? 3_000 : min(10_000, max(3_000, (durationMS ?? 600_000) / 120))
        return !takes.contains {
            // A better one may soon follow a dull one.
            max($0.positionMS, positionMS) - min($0.positionMS, positionMS) < ($0.look.detail > Self.rich ? spacing : 3_000)
        }
    }

    mutating func keep(_ take: Take) {
        guard take.look.detail > Self.plain, !takes.contains(where: { $0.positionMS == take.positionMS }) else { return }
        takes.insert(take, at: takes.firstIndex { $0.positionMS > take.positionMS } ?? takes.count)
        guard takes.count > Self.capacity else { return }
        // Let go of the one that its neighbors stand for best. The first one stays, and the last few: which of those is
        // the ending is only known then.
        let length = Float(max(1, takes[takes.count - 1].positionMS - takes[0].positionMS))
        let middle = 1..<(takes.count - 4)
        let weakest = middle.min { worth($0, length) < worth($1, length) }
        if let weakest { takes.remove(at: weakest) }
    }

    private func worth(_ index: Int, _ length: Float) -> Float {
        let before = takes[index - 1], after = takes[index + 1], own = takes[index]
        // How much of the film would be left without a picture.
        let gap = Float(after.positionMS - before.positionMS)
        let different = min(own.look.difference(from: before.look), own.look.difference(from: after.look))
        return gap / length * Float(Self.capacity) / 2 + different / 54
    }

    /// Up to `count` pictures that stand for the sitting: the first and the last one, and between them those that lie
    /// furthest apart in time and look. Each can play on for as long as it did.
    func moments(durationMS: UInt64?, leavingOut asides: [WatchedAside] = [], count: Int = 6) -> [WatchedMoment] {
        // Some films are drawn in flat colors or lit softly, and have less to see in every shot.
        let details = takes.map(\.look.detail).sorted()
        let enough = min(Self.rich, details.isEmpty ? 0 : details[details.count / 2] * 0.6)
        let eligible = takes.compactMap { take -> (take: Take, length: UInt64)? in
            guard take.look.detail >= enough,
                  !asides.contains(where: { $0.startMS <= take.positionMS && take.positionMS < $0.endMS }) else { return nil }
            let left = played(from: take.positionMS)
            let atTheEnd = durationMS.map { $0 < take.positionMS + left + 2_500 } ?? false
            guard left >= (atTheEnd ? Self.shortestMS : Self.excerptMS) else { return nil }
            return (take, min(left, Self.excerptMS))
        }
        guard let first = eligible.first, let last = eligible.last else { return [] }
        let length = Double(last.take.positionMS - first.take.positionMS) / 1_000
        // The ending is what the viewer comes back for.
        var chosen = length >= 6 ? [first, last] : [last]
        while chosen.count < count {
            var best: (score: Double, pick: (take: Take, length: UInt64))?
            for candidate in eligible {
                let at = Double(candidate.take.positionMS)
                let apart = chosen.map { abs(Double($0.take.positionMS) - at) / 1_000 }.min() ?? 0
                let different = Double(chosen.map { $0.take.look.difference(from: candidate.take.look) }.min() ?? 0)
                guard apart >= max(6, length * 0.053), different >= 8 else { continue }
                let score = min(1, different / 54) * 0.48 + min(1, apart / (length * 0.2)) * 0.38
                    + min(1, Double(candidate.take.look.detail) / 14) * 0.14
                if score > best?.score ?? 0 { best = (score, candidate) }
            }
            guard let best else { break }
            chosen.append(best.pick)
        }
        return chosen.sorted { $0.take.positionMS < $1.take.positionMS }.map {
            WatchedMoment(positionMS: $0.take.positionMS, lengthMS: $0.length, picture: $0.take.picture, aspect: $0.take.aspect)
        }
    }
}
