import Observation
import SwiftUI

/// One admitted order. Construct this on the index reader's dispatcher once,
/// including positions for the cards whose artwork hasn't arrived.
struct LibraryGroupIndex: Hashable, Sendable {
    struct Group: Hashable, Sendable {
        let label: String
        let members: Range<Int>

        var countLabel: String { members.count == 1 ? "1 title" : "\(members.count) titles" }
    }

    let requestID: String
    let field: BrowseSortField
    let groups: [Group]
    private let positions: [String: Int]

    init?(requestID: String, field: BrowseSortField, starts: [(Int, String)], cards: [BrowseCard]) {
        guard !cards.isEmpty, starts.first?.0 == 0, starts.count <= cards.count else { return nil }
        var runs: [Group] = []
        for (i, (start, label)) in starts.enumerated() {
            let end = i + 1 < starts.count ? starts[i + 1].0 : cards.count
            guard start >= 0, start < end, end <= cards.count, !label.isEmpty else { return nil }
            runs.append(Group(label: label, members: start..<end))
        }
        var map = [String: Int](minimumCapacity: cards.count)
        for (index, card) in cards.enumerated() {
            guard map.updateValue(index, forKey: card.key) == nil else { return nil }
        }
        self.requestID = requestID
        self.positions = map
        self.field = field
        groups = runs
    }

    func position(of key: String) -> Int? { positions[key] }

    func group(at position: Int) -> Int {
        var low = 0, high = groups.count
        while low + 1 < high {
            let mid = (low + high) / 2
            if groups[mid].members.lowerBound <= position { low = mid } else { high = mid }
        }
        return low
    }

    // A filtered result can be one long run. Keep the edge useful by
    // seeking through that run without inventing new labels or pulses.
    var stops: Int { groups.count == 1 ? groups[0].members.count : groups.count }
    func ordinal(for stop: Int) -> Int { groups.count == 1 ? 0 : stop }
    func position(for stop: Int) -> Int { groups.count == 1 ? stop : groups[stop].members.lowerBound }

    func destination(_ fraction: CGFloat) -> Int {
        Int((min(1, max(0, fraction)) * CGFloat(stops - 1)).rounded())
    }
}

/// A deliberate jump keeps its exact group even in a mixed row or when
/// the final row can't reach the top. The next manual scroll takes over.
@MainActor @Observable
final class LibraryCursor {
    private(set) var active = 0
    private(set) var stop = 0
    private enum Mode { case idle, scrolling, choosing }
    private var mode = Mode.idle
    var expanded: Bool { mode == .choosing }
    var scrolling: Bool { mode == .scrolling }
    private(set) var flash: Date?
    private(set) var activity = 0
    var dragging = false

    // Swipes and deceleration only move the grip and the toolbar label.
    // Layout updates produced by scrollTo must not undo an exact jump.
    func follow(_ ordinal: Int, moving: Bool, stop: Int? = nil) {
        guard !expanded, !dragging else { return }
        self.stop = stop ?? ordinal
        active = ordinal
        if moving {
            mode = .scrolling
            activity &+= 1
        }
    }

    func choose(_ ordinal: Int, stop: Int? = nil) {
        if !dragging || !expanded || active != ordinal { flash = Date() }
        self.stop = stop ?? ordinal
        active = ordinal
        mode = .choosing
        activity &+= 1
    }

    func resumeScrolling() {
        if expanded { collapse() }
    }

    func endFlash() { flash = nil }

    func collapse() {
        guard !dragging else { return }
        mode = .idle
        flash = nil
    }

    func endDrag() {
        dragging = false
        activity &+= 1
    }
}

private extension BrowseSortField {
    var marker: String? {
        switch self {
        case .title: nil
        case .dateAdded: "calendar.badge.plus"
        case .createdAt: "doc"
        case .releaseDate: "calendar"
        case .lastWatched: "clock.arrow.circlepath"
        case .rating: "star.fill"
        case .runtime: "clock"
        case .popularity: "chart.line.uptrend.xyaxis"
        case .bitrate: "waveform"
        case .fileSize: "internaldrive"
        case .contentRating: "shield"
        case .resolution: "rectangle.inset.filled"
        }
    }

    var panelWidth: CGFloat {
        switch self {
        case .title: 96
        case .releaseDate, .resolution, .contentRating: 122
        case .dateAdded, .createdAt, .lastWatched: 138
        case .rating, .popularity: 134
        case .fileSize, .runtime, .bitrate: 156
        }
    }
}

/// Only the mounted rail publishes a label. Changing libraries or removing
/// the grid also removes the preference, even during a fling.
struct LibraryScrollGroup: PreferenceKey {
    static let defaultValue: String? = nil
    static func reduce(value: inout String?, nextValue: () -> String?) {
        if let label = nextValue() { value = label }
    }
}

/// This overlay receives the existing spacer's width. A tight header keeps
/// its controls intact and lets the grip alone indicate progress.
struct LibraryGroupHint: View {
    let label: String?
    @Environment(\.accessibilityReduceMotion) private var reduced

    var body: some View {
        ZStack {
            if let label {
                ViewThatFits(in: .horizontal) {
                    Text(label).font(.subheadline.weight(.semibold))
                        .padding(.horizontal, 8).padding(.vertical, 3)
                        .frame(minWidth: 26, minHeight: 26)
                        .background(BrowsePalette.accent.opacity(0.12), in: Capsule())
                        .fixedSize()
                    Text(label).font(.caption.weight(.semibold)).fixedSize()
                    Color.clear.frame(width: 0, height: 0)
                }
                .monospacedDigit()
                .foregroundStyle(BrowsePalette.accent)
                .transition(.opacity)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .animation(reduced ? nil : .easeOut(duration: 0.14), value: label != nil)
        .accessibilityHidden(true)
        .allowsHitTesting(false)
    }
}

// Back to top sits 16 points from the bottom and is 48 points tall.
// Only the wider controls need clearance. The edge lane runs the full height.
private let libraryShortcutClearance: CGFloat = 72

/// Away from the grip the rail only owns the grid's trailing inset.
struct LibraryGripArea: Shape {
    static let width: CGFloat = 48
    static let margin: CGFloat = 14
    let center: CGFloat

    // Shift the entire target into view at either end. The shortcut
    // leaves the last 48 points clear even when it is visible.
    private func contact(height: CGFloat) -> ClosedRange<CGFloat> {
        let length = min(56, height)
        let top = min(max(0, center - length / 2), height - length)
        return top...(top + length)
    }

    func path(in rect: CGRect) -> Path {
        let band = contact(height: rect.height)
        var path = Path()
        path.addRect(CGRect(x: rect.maxX - 16, y: rect.minY, width: 16, height: rect.height))
        path.addRect(CGRect(x: rect.minX, y: rect.minY + band.lowerBound,
                            width: rect.width - 16, height: band.upperBound - band.lowerBound))
        return path
    }

    /// A gutter tap seeks directly. A grab keeps the finger's original
    /// offset unless it would prevent reaching the first or last stop.
    func fraction(from press: CGFloat, to y: CGFloat, height: CGFloat) -> CGFloat {
        let travel = max(1, height - 2 * Self.margin)
        let start = contact(height: height).contains(press) ? center : press
        let delta = y - press
        let room = delta < 0 ? press : height - press
        let distance = delta < 0 ? start - Self.margin : Self.margin + travel - start
        let position = start + delta * max(1, distance / max(1, room - 1))
        return min(1, max(0, (position - Self.margin) / travel))
    }
}

struct LibraryCursorRail: View {
    let index: LibraryGroupIndex
    let cursor: LibraryCursor
    let jump: (Int) -> Void
    @GestureState private var held = false
    @State private var drag: (origin: LibraryGripArea, fraction: CGFloat)?
    @Environment(\.accessibilityReduceMotion) private var reduced
    @ScaledMetric private var textScale: CGFloat = 1

    private var ordinal: Int { min(cursor.active, index.groups.count - 1) }
    private var active: LibraryGroupIndex.Group { index.groups[ordinal] }
    private var fraction: CGFloat { drag?.fraction ?? CGFloat(cursor.stop) / CGFloat(max(1, index.stops - 1)) }
    private var adjustment: Int { index.groups.count == 1 ? max(index.stops / 20, 1) : 1 }
    private var spokenValue: String {
        let group = "\(active.label), \(active.countLabel)"
        return index.groups.count == 1 ? "\(group), title \(cursor.stop + 1)" : group
    }
    private var scale: CGFloat { min(1.45, max(1, textScale)) }

    var body: some View {
        GeometryReader { box in
            let height = box.size.height
            let track = max(1, height - 2 * LibraryGripArea.margin)
            let y = LibraryGripArea.margin + track * fraction
            let area = LibraryGripArea(center: y)
            ZStack(alignment: .topTrailing) {
                // Only the wing marks should show beside the nearby labels.
                if cursor.expanded {
                    ruler(track: track, y: y)
                        .frame(width: 26, height: height)
                        .allowsHitTesting(false).accessibilityHidden(true)
                }
                panel(in: box.size, thumb: y)
                    .allowsHitTesting(cursor.expanded)
                    .accessibilityHidden(!cursor.expanded)
                grip(y: y)
                    .frame(width: LibraryGripArea.width, height: height)
                    .contentShape(area)
                    .gesture(DragGesture(minimumDistance: 0)
                        .updating($held) { _, held, _ in held = true }
                        .onChanged { value in
                            let origin = drag?.origin ?? area
                            let fraction = origin.fraction(from: value.startLocation.y, to: value.location.y, height: height)
                            drag = (origin, fraction)
                            let target = index.destination(fraction)
                            if !cursor.dragging || target != cursor.stop { jump(target) }
                            cursor.dragging = true
                        }.onEnded { _ in endDrag() })
                    // GestureState resets even if the OS cancels a drag.
                    .onChange(of: held) { _, held in
                        if !held && drag != nil { endDrag() }
                    }
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Jump by \(index.field.label)")
                    .accessibilityValue(spokenValue)
                    .accessibilityAdjustableAction { direction in
                        switch direction {
                        case .increment: jump(min(index.stops - 1, cursor.stop + adjustment))
                        case .decrement: jump(max(0, cursor.stop - adjustment))
                        @unknown default: break
                        }
                    }
                    .accessibilityIdentifier("library-group-cursor")
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
            .animation(reduced ? nil : .easeOut(duration: 0.16), value: cursor.expanded)
        }
        .preference(key: LibraryScrollGroup.self, value: cursor.scrolling ? active.label : nil)
        .task(id: cursor.flash) {
            guard cursor.flash != nil else { return }
            do { try await Task.sleep(for: .milliseconds(720)) } catch { return }
            cursor.endFlash()
        }
        .task(id: cursor.activity) {
            guard cursor.expanded || cursor.scrolling else { return }
            let duration: Duration = cursor.expanded ? .milliseconds(1250) : .milliseconds(650)
            do { try await Task.sleep(for: duration) } catch { return }
            cursor.collapse()
        }
        .onDisappear {
            endDrag()
            cursor.collapse()
        }
    }

    private func endDrag() {
        drag = nil
        cursor.endDrag()
    }

    private func ruler(track: CGFloat, y: CGFloat) -> some View {
        let ticks = min(index.stops, max(2, Int(track / 7)))
        // Read before the canvas draws, so that another look draws it again.
        let muted = BrowsePalette.muted
        let accent = BrowsePalette.accent
        return Canvas { context, size in
            let x = size.width - 8
            context.fill(Path(CGRect(x: x - 0.5, y: 14, width: 1, height: track)),
                         with: .color(muted.opacity(0.32)))
            context.fill(Path(CGRect(x: x - 0.75, y: 14, width: 1.5, height: max(0, y - 14))),
                         with: .color(accent.opacity(0.65)))
            for tick in 0..<ticks {
                let top = 14 + CGFloat(tick) * track / CGFloat(max(1, ticks - 1))
                let major = tick % 5 == 0 || tick == ticks - 1
                let length: CGFloat = major ? 6 : 3
                context.fill(Path(CGRect(x: x - length, y: top, width: length, height: 1)),
                             with: .color(muted.opacity(major ? 0.84 : 0.56)))
            }
        }
    }

    private func grip(y: CGFloat) -> some View {
        let open = cursor.expanded
        let accent = BrowsePalette.accent
        return Canvas { context, size in
            let x = size.width - 8
            let thumb = open ? CGRect(x: x - 3, y: y - 13, width: 6, height: 26)
                             : CGRect(x: x - 2, y: y - 10, width: 4, height: 20)
            if open {
                context.fill(Path(roundedRect: thumb.insetBy(dx: -3, dy: -3), cornerRadius: 6),
                             with: .color(accent.opacity(0.18)))
            }
            context.fill(Path(roundedRect: thumb, cornerRadius: 3), with: .color(accent))
        }
    }

    private func panel(in size: CGSize, thumb: CGFloat) -> some View {
        let step = 44 * scale
        let inset = 40 * scale
        let bottom = max(size.height - libraryShortcutClearance, 2 * inset)
        let center = min(max(thumb, inset), bottom - inset)
        func room(_ height: CGFloat) -> Int {
            min(2, max(0, Int((height - inset) / step)))
        }
        let above = min(ordinal, room(center))
        let below = min(index.groups.count - 1 - ordinal, room(bottom - center))
        let shown = (ordinal - above)...(ordinal + below)
        let height = 2 * inset + CGFloat(above + below) * step
        let anchor = inset + CGFloat(above) * step
        let width = max(80 * scale, min(size.width - 12, (index.field.panelWidth + 16) * scale))
        let thumbStyle = LibraryThumb(width: width / scale, above: above, below: below,
                                      neck: min(17, max(-17, (thumb - center) / scale)),
                                      scale: scale, fraction: fraction, start: cursor.flash)
        let origin = UnitPoint(x: 1, y: anchor / height)
        return ZStack(alignment: .topTrailing) {
            if cursor.expanded {
                thumbStyle
                    .allowsHitTesting(false).accessibilityHidden(true)
                    .transition(.modifier(active: Fold(anchor: origin, open: false),
                                          identity: Fold(anchor: origin, open: true)))
                VStack(alignment: .trailing, spacing: 0) {
                    ForEach(shown, id: \.self) { i in
                        let width = thumbStyle.labelWidth(distance: abs(i - ordinal))
                        unit(i).frame(width: width, height: i == ordinal ? 70 * scale : step)
                    }
                }
                .padding(.top, 5 * scale)
                .padding(.trailing, 18)
                .transition(.asymmetric(
                    insertion: .opacity.animation(reduced ? nil : .easeOut(duration: 0.09).delay(0.07)),
                    removal: .opacity.animation(reduced ? nil : .easeIn(duration: 0.06))
                ))
            }
        }
        .frame(width: width + 11, height: height, alignment: .topTrailing)
        .offset(y: center - anchor)
    }

    private struct Fold: ViewModifier {
        let anchor: UnitPoint
        let open: Bool

        func body(content: Content) -> some View {
            content.scaleEffect(x: open ? 1 : 0.04, y: open ? 1 : 0.24, anchor: anchor)
                .opacity(open ? 1 : 0)
        }
    }

    private func pointSize(_ label: String, distance: Int) -> CGFloat {
        let initial = index.field == .title && label.count <= 3
        if distance == 2 { return initial ? 16 : 13 }
        if distance == 1 { return initial ? 21 : 15 }
        if initial { return 31 }
        return label.count <= 5 ? 22 : label.count <= 8 ? 18 : 16
    }

    private func unit(_ i: Int) -> some View {
        let distance = abs(i - ordinal)
        let selected = i == ordinal
        let group = index.groups[i]
        let tint = BrowsePalette.accent
        return Button { jump(i) } label: {
            VStack(spacing: 2) {
                HStack(spacing: 5) {
                    if selected, let symbol = index.field.marker {
                        Image(systemName: symbol).font(.system(size: 16 * scale))
                            .foregroundStyle(tint).accessibilityHidden(true)
                    }
                    Text(group.label)
                        .font(.system(size: pointSize(group.label, distance: distance) * scale,
                                      weight: selected ? .bold : .medium))
                        .monospacedDigit().lineLimit(1).minimumScaleFactor(0.65)
                }
                if selected {
                    Text(group.countLabel).font(.system(size: 12 * scale, weight: .medium))
                        .foregroundStyle(tint).lineLimit(1).minimumScaleFactor(0.75)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .foregroundStyle(distance == 2 ? BrowsePalette.muted : BrowsePalette.text.opacity(selected ? 1 : 0.89))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The card's own artwork or title supplies the bounds. Never intercept a
/// poster hold, play button or VoiceOver action. Only matching views animate.
struct LibrarySweep: ViewModifier {
    let start: Date?
    var underline = false
    @Environment(\.accessibilityReduceMotion) private var reduced

    func body(content: Content) -> some View {
        content.overlay(alignment: .bottomLeading) {
            if let start {
                TimelineView(.animation(minimumInterval: 1 / 60, paused: reduced)) { tick in
                    let t = min(1, max(0, tick.date.timeIntervalSince(start) / 0.72))
                    let x: CGFloat = reduced ? 0.5 : -0.35 + 1.7 * t
                    let tint = BrowsePalette.accent
                    let gradient = LinearGradient(colors: [tint.opacity(0.62), tint, BrowsePalette.text, tint, tint.opacity(0.62)],
                        startPoint: UnitPoint(x: x - 0.28, y: 0.45), endPoint: UnitPoint(x: x + 0.28, y: 0.55))
                    if underline {
                        Rectangle().fill(gradient).frame(height: 2).offset(y: 2).opacity(reduced ? 1 : min(1, (1 - t) * 2.7))
                    } else {
                        RoundedRectangle(cornerRadius: 4).inset(by: 2).strokeBorder(gradient, lineWidth: 2)
                            .opacity(reduced ? 1 : min(1, (1 - t) * 2.7))
                    }
                }
                .allowsHitTesting(false).accessibilityHidden(true)
            }
        }
    }
}

