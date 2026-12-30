import Foundation

/// Where the two pictures between episodes go. Both stay whole. On a wide screen they meet in the middle. On a tall one
/// what is over is above what comes.
struct CutLayout: Equatable, Sendable {
    struct Insets: Equatable, Sendable {
        var top = 0.0, leading = 0.0, bottom = 0.0, trailing = 0.0
    }

    let isTall: Bool
    let past: CGRect
    let onward: CGRect
    /// On a wide screen the picture before that one shows at the edge.
    let before: CGRect?

    /// `aspect` is that of the pictures, `words` the height of what is said below each, `bar` that of the buttons above.
    init(size: CGSize, insets: Insets, aspect: Double, words: Double, bar: Double = 48) {
        let aspect = min(2.8, max(0.5, aspect.isFinite ? aspect : 16.0 / 9))
        let width = Double(size.width), height = Double(size.height)
        let top = insets.top + bar, bottom = max(insets.bottom, 8)
        isTall = height > width
        if isTall {
            let room = max(0, height - top - bottom)
            let across = max(0, min(width - insets.leading - insets.trailing, (room / 2 - words) * aspect))
            let tall = across / aspect
            let y = top + max(0, room - 2 * (tall + words)) / 2
            past = CGRect(x: (width - across) / 2, y: y, width: across, height: tall)
            onward = past.offsetBy(dx: 0, dy: tall + words)
            before = nil
        } else {
            let sliver = 44.0, gap = 2.0
            // The camera can lie on either side, and nothing may hide behind it.
            let half = width / 2 - max(insets.leading, insets.trailing)
            let room = max(0, height - top - bottom - words)
            let across = max(0, min(width * 0.43, height * 0.49 * aspect, half - sliver - gap, room * aspect))
            let tall = across / aspect
            let y = min(max(top, height / 2 - tall / 2 - 4), height - bottom - words - tall)
            past = CGRect(x: width / 2 - across, y: y, width: across, height: tall)
            onward = CGRect(x: width / 2, y: y, width: across, height: tall)
            before = CGRect(x: past.minX - gap - sliver, y: y, width: sliver, height: tall)
        }
    }

    /// One picture alone, with its words below it.
    static func single(size: CGSize, insets: Insets, aspect: Double, words: Double) -> CGRect {
        let aspect = min(2.8, max(0.5, aspect.isFinite ? aspect : 16.0 / 9))
        let width = Double(size.width), height = Double(size.height)
        let across = width - 2 * max(insets.leading, insets.trailing)
        let room = max(0, height - insets.top - max(insets.bottom, 8) - words - 8)
        let shown = max(0, min(across, room * aspect))
        let tall = shown / aspect
        return CGRect(x: (width - shown) / 2, y: insets.top + 8 + (room - tall) / 2, width: shown, height: tall)
    }

    /// What stands on the left, each below the one before, and one more on the right. That one is beside them where there is
    /// room, and below what would be in its way where there is none.
    static func corners(width: CGFloat, left: [CGSize], right: CGSize, gap: CGFloat = 8) -> (left: [CGRect], right: CGRect) {
        var y: CGFloat = 0
        var places: [CGRect] = []
        for size in left {
            places.append(CGRect(origin: CGPoint(x: 0, y: y), size: size))
            if size.width > 0, size.height > 0 { y += size.height + gap }
        }
        var last = CGRect(origin: CGPoint(x: max(0, width - right.width), y: 0), size: right)
        for place in places where !place.isEmpty && !last.isEmpty {
            let beside = place.maxX + gap <= last.minX
            let apart = last.maxY + gap <= place.minY || place.maxY + gap <= last.minY
            if !beside, !apart { last.origin.y = place.maxY + gap }
        }
        return (places, last)
    }

    /// The whole of a picture in the middle of `space`.
    static func fit(_ aspect: Double, in space: CGRect) -> CGRect {
        guard aspect > 0, aspect.isFinite, space.width > 0, space.height > 0 else { return space }
        let wide = Double(space.width) / Double(space.height) > aspect
        let width = wide ? Double(space.height) * aspect : Double(space.width)
        let height = wide ? Double(space.height) : Double(space.width) / aspect
        return CGRect(x: Double(space.midX) - width / 2, y: Double(space.midY) - height / 2, width: width, height: height)
    }

    /// The smallest one that leaves nothing of `space` free.
    static func fill(_ aspect: Double, over space: CGRect) -> CGRect {
        guard aspect > 0, aspect.isFinite, space.width > 0, space.height > 0 else { return space }
        let wide = Double(space.width) / Double(space.height) > aspect
        let width = wide ? Double(space.width) : Double(space.height) * aspect
        let height = wide ? Double(space.width) / aspect : Double(space.height)
        return CGRect(x: Double(space.midX) - width / 2, y: Double(space.midY) - height / 2, width: width, height: height)
    }

    /// How something moves from one place to another, seen from the upper left corner of the screen.
    struct Move: Equatable, Sendable {
        var x = 1.0, y = 1.0, offset = CGSize.zero

        init() {}
        init(_ from: CGRect, to: CGRect) {
            guard from.width > 0, from.height > 0 else { return }
            x = Double(to.width / from.width)
            y = Double(to.height / from.height)
            offset = CGSize(width: Double(to.minX) - Double(from.minX) * x, height: Double(to.minY) - Double(from.minY) * y)
        }
    }
}
