import SwiftUI
import UIKit

enum PosterAction: String, CaseIterable {
    case details = "Details"
    case save = "Save"
    case connections = "Connections"

    var symbol: String {
        switch self {
        case .details: "info.circle"
        case .save: "bookmark"
        case .connections: "point.3.connected.trianglepath.dotted"
        }
    }

    var spoken: String { self == .save ? "Save to collection" : rawValue }
}

/// The menu covers the art. The card's real caption remains below it.
struct PosterMenu: Equatable {
    enum Shape { case portrait, landscape, full }

    let shape: Shape
    let rows: [PosterAction]

    // On a short Continue Watching cover the duplicate Details row
    // would overlap the caption. Tapping the front still opens Details.
    func visibleRows(in size: CGSize) -> [PosterAction] {
        if shape == .landscape, rows.count == 3, size.width * 9 / 16 < 44 * CGFloat(rows.count) {
            return rows.filter { $0 != .details }
        }
        return rows
    }

    func height(in size: CGSize) -> CGFloat {
        let art: CGFloat = switch shape {
        case .portrait: size.width * 1.5
        case .landscape: size.width * 9 / 16
        case .full: size.height
        }
        return min(max(art, 44 * CGFloat(visibleRows(in: size).count)), size.height)
    }

    func action(at y: CGFloat, in size: CGSize) -> PosterAction? {
        let rows = visibleRows(in: size)
        let height = height(in: size)
        guard y >= 0, y < height, !rows.isEmpty else { return nil }
        return rows[min(Int(y / height * CGFloat(rows.count)), rows.count - 1)]
    }
}

/// A hold is a preview until the finger moves. Once engaged, horizontal
/// travel is unrestricted so a thumb can move clear of the lettering.
struct PosterHold {
    let origin: CGPoint
    let menu: PosterMenu
    let size: CGSize
    private(set) var selected: PosterAction?
    private var engaged = false

    init(at point: CGPoint, menu: PosterMenu, size: CGSize) {
        origin = point
        self.menu = menu
        self.size = size
    }

    mutating func move(to point: CGPoint) {
        if !engaged {
            guard hypot(point.x - origin.x, point.y - origin.y) >= 8 else { return }
            engaged = true
        }
        selected = menu.action(at: point.y, in: size)
    }
}

/// Keep the recognizers on a stationary plane. The turning face underneath
/// changes width throughout the animation and cannot own drag coordinates.
struct PosterTouchSurface: UIViewRepresentable {
    let menu: PosterMenu
    let current: @MainActor () -> Bool
    let preview: @MainActor (Bool, PosterAction?) -> Void
    let tap: @MainActor () -> Void
    let perform: @MainActor (PosterAction) -> Void

    func makeUIView(context: Context) -> Surface { Surface(self) }

    func updateUIView(_ view: Surface, context: Context) {
        view.input = self
    }

    final class Surface: UIView {
        var input: PosterTouchSurface
        private var hold: PosterHold?
        private var initial: PosterTouchSurface?

        init(_ input: PosterTouchSurface) {
            self.input = input
            super.init(frame: .zero)
            isAccessibilityElement = false
            let press = UILongPressGestureRecognizer(target: self, action: #selector(pressed))
            press.minimumPressDuration = 0.45
            press.allowableMovement = 10
            let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
            tap.require(toFail: press)
            addGestureRecognizer(press)
            addGestureRecognizer(tap)
        }

        required init?(coder: NSCoder) { nil }

        @objc private func tapped() {
            if input.current() { input.tap() }
        }

        @objc private func pressed(_ press: UILongPressGestureRecognizer) {
            track(press.state, at: press.location(in: self))
        }

        func track(_ state: UIGestureRecognizer.State, at point: CGPoint) {
            if state == .began, input.current() {
                initial = input
                hold = PosterHold(at: point, menu: input.menu, size: bounds.size)
                input.preview(true, nil)
                return
            }
            guard var active = hold, let start = initial else { return }
            let valid = active.size == bounds.size && active.menu == input.menu && start.current() && input.current()
            if valid && state == .changed {
                active.move(to: point)
                if active.selected != hold?.selected { input.preview(true, active.selected) }
                hold = active
                return
            }
            initial = nil
            hold = nil
            input.preview(false, nil)
            // Never commit an unseen option on a jump in the final touch event.
            if valid, state == .ended, let action = active.selected,
               input.menu.action(at: point.y, in: bounds.size) == action {
                start.perform(action)
            }
        }
    }
}

struct ConnectionPosterBack: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @ScaledMetric(relativeTo: .subheadline) private var rowType: CGFloat = 15
    let menu: PosterMenu
    let selected: PosterAction?
    var held = true

    var body: some View {
        GeometryReader { metrics in
            let rows = menu.visibleRows(in: metrics.size)
            let height = menu.height(in: metrics.size)
            VStack(spacing: 0) {
                ForEach(rows, id: \.self) { action in
                    row(action, width: metrics.size.width)
                        .frame(width: metrics.size.width, height: height / CGFloat(rows.count))
                        .background(selected == action ? ShellPalette.accent.opacity(0.17) : .clear)
                        .overlay(alignment: .top) {
                            if action != rows.first {
                                Rectangle().fill(ShellPalette.muted.opacity(0.27)).frame(height: 0.7)
                            }
                        }
                        .overlay {
                            if selected == action {
                                Rectangle().strokeBorder(ShellPalette.accent, lineWidth: 1.5)
                            }
                        }
                }
            }
            .background {
                // Only the held poster needs a live material. The caption
                // below the artwork must stay sharp throughout the turn.
                if held && !opaque {
                    Rectangle().fill(.ultraThinMaterial)
                        .overlay(ShellPalette.canvas.opacity(0.76))
                } else {
                    ShellPalette.canvas
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: menu.shape == .full ? 3 : 0))
            .overlay(RoundedRectangle(cornerRadius: menu.shape == .full ? 3 : 0)
                .strokeBorder(ShellPalette.muted.opacity(0.42), lineWidth: 1))
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private func row(_ action: PosterAction, width: CGFloat) -> some View {
        let down = selected == action
        let compact = width < 132
        let inset: CGFloat = compact ? 6 : 12
        let gap: CGFloat = compact ? 5 : 9
        let icon: CGFloat = width < 100 ? 0 : compact ? 16 : min(30, rowType * 1.4)
        // Fit the longest word once so all rows keep the same type size.
        let room = width - inset * 2 - (icon == 0 ? 0 : gap + icon)
        let size = min(rowType, max(11, room / 6.1))
        return HStack(spacing: gap) {
            if icon > 0 {
                Image(systemName: action.symbol)
                    .foregroundStyle(action == .connections || down ? ShellPalette.accent : ShellPalette.text)
                    .font(.system(size: min(size + 1, icon)))
                    .frame(width: icon)
            }
            Text(action.rawValue)
                .lineLimit(1)
                .allowsTightening(true)
                .minimumScaleFactor(0.62)
                .foregroundStyle(down ? ShellPalette.accent : ShellPalette.text)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.system(size: size, weight: .semibold))
        .padding(.horizontal, inset)
        .scaleEffect(down && !reduceMotion ? 0.95 : 1)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.09), value: down)
    }
}
