import SwiftUI
import FerrexDesign

/// The panel behind the buttons, drawn in local points relative to the grip.
/// The only animation clock is the brief flash shared with matching covers.
struct LibraryThumb: View {
    let width: CGFloat
    let above: Int
    let below: Int
    let neck: CGFloat
    let scale: CGFloat
    let fraction: CGFloat
    let start: Date?
    @Environment(\.accessibilityReduceMotion) private var reduced

    private var near: CGFloat { width - 32 }
    private var far: CGFloat { near - 16 }

    func labelWidth(distance: Int) -> CGFloat {
        let span = distance == 0 ? width : distance == 1 ? near : far
        return max(1, (span - 13) * scale)
    }

    // Observe the same palette and decoded picture as the page, even when
    // the motion clock is paused. Never decode or crop a new image per frame.
    private struct Paint {
        let accent = BrowsePalette.accent
        let drawer = BrowsePalette.drawer
        let canvas = BrowsePalette.canvas
        let picture = FerrexLook.current.picture.map { Image(decorative: $0.cgImage, scale: $0.scale) }
    }

    var body: some View {
        let paint = Paint()
        TimelineView(.animation(minimumInterval: 1 / 60, paused: reduced || start == nil)) { tick in
            let elapsed = start.map { tick.date.timeIntervalSince($0) } ?? 0.72
            let phase: CGFloat = reduced ? 1 : CGFloat(min(1, max(0, elapsed / 0.72)))
            Canvas { context, size in
                context.translateBy(x: size.width - 8, y: (40 + 44 * CGFloat(above)) * scale)
                context.scaleBy(x: scale, y: scale)
                draw(in: &context, phase: phase, paint: paint)
            }
        }
    }

    private func draw(in context: inout GraphicsContext, phase: CGFloat, paint: Paint) {
        func crest(_ delay: CGFloat) -> CGFloat {
            let t = min(1, max(0, (phase - delay) / 0.55))
            let light = 4 * t * (1 - t)
            return light * light
        }
        let accent = paint.accent
        let first = near + 3 * crest(0.12)
        let second = far + 4.5 * crest(0.31)
        for (count, sign) in [(above, CGFloat(-1)), (below, CGFloat(1))] where count > 0 {
            func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: -x, y: sign * (35 + y)) }
            let end = CGFloat(count) * 44
            let last = count == 1 ? first : second
            let wing = Path { path in
                path.move(to: p(0, end + 4))
                path.addCurve(to: p(last, end - 18), control1: p(0, end - 9), control2: p(last, end + 10))
                if count == 2 {
                    path.addCurve(to: p(first, 19), control1: p(second, end - 49), control2: p(first, 51))
                }
                path.addCurve(to: p(first + 22, -2), control1: p(first, 3), control2: p(first + 7, -2))
                path.addLine(to: p(first + 12, -33))
                path.addLine(to: p(0, -33))
                path.closeSubpath()
            }
            context.fill(wing, with: .color(paint.drawer))
            let wash = Gradient(colors: [accent.opacity(0.085 + 0.06 * crest(0.1)), paint.canvas.opacity(0.5)])
            context.fill(wing, with: .linearGradient(wash, startPoint: p(0, 0), endPoint: p(0, end)))
            context.stroke(wing, with: .color(accent.opacity(0.52 + 0.21 * crest(0.24))), lineWidth: 1)
            for i in 0..<count {
                let y = 22 + 44 * CGFloat(i)
                var tick = Path()
                tick.move(to: p(7, y))
                tick.addLine(to: p(0, y))
                context.stroke(tick, with: .color(accent), lineWidth: 1.25)
            }
        }
        let tab = Path { path in
            path.move(to: CGPoint(x: 1, y: neck - 9))
            path.addCurve(to: CGPoint(x: -31, y: -35), control1: CGPoint(x: 1, y: neck - 17),
                          control2: CGPoint(x: -8, y: -35))
            path.addLine(to: CGPoint(x: 17 - width, y: -35))
            path.addQuadCurve(to: CGPoint(x: -width, y: -18), control: CGPoint(x: -width, y: -35))
            path.addLine(to: CGPoint(x: -width, y: 18))
            path.addQuadCurve(to: CGPoint(x: 17 - width, y: 35), control: CGPoint(x: -width, y: 35))
            path.addLine(to: CGPoint(x: -31, y: 35))
            path.addCurve(to: CGPoint(x: 1, y: neck + 9), control1: CGPoint(x: -8, y: 35),
                          control2: CGPoint(x: 1, y: neck + 17))
            path.closeSubpath()
        }
        context.fill(tab, with: .color(paint.drawer))
        var reflection = context
        reflection.clip(to: tab)
        if let picture = paint.picture {
            // Match the phone strip on Android. Moving the clip down the
            // picture follows the drag even between two group stops.
            let w: CGFloat = 1 / 0.0021
            let h: CGFloat = 70 / 0.22
            let rect = CGRect(x: -width - (w - width) * 0.65,
                              y: -35 - (h - 70) * (0.1 + 0.8 * fraction), width: w, height: h)
            var layer = reflection
            layer.opacity *= 0.67
            layer.draw(picture, in: rect)
        }
        let glass = Gradient(colors: [accent.opacity(0.14), accent.opacity(0.19), accent.opacity(0.40)])
        context.fill(tab, with: .linearGradient(glass, startPoint: CGPoint(x: -width, y: 0), endPoint: .zero))
        ripple(in: &reflection, phase: phase, accent: accent)
        context.stroke(tab, with: .color(accent), lineWidth: 1.2)
    }

    private func ripple(in context: inout GraphicsContext, phase: CGFloat, accent: Color) {
        func fold(_ x: CGFloat) -> Path {
            let curl = 6 * sin(0.078 * x + 4 * fraction)
            return Path { path in
                path.move(to: CGPoint(x: x + curl + 9, y: -50))
                path.addCurve(to: CGPoint(x: x + 2, y: 4), control1: CGPoint(x: x - 18, y: -15),
                              control2: CGPoint(x: x + 19 - curl, y: -14))
                path.addCurve(to: CGPoint(x: x + 16 + curl, y: 50), control1: CGPoint(x: x + curl - 14, y: 21),
                              control2: CGPoint(x: x + 6, y: 22))
            }
        }
        for i in 0..<6 {
            let line = fold(-width * (CGFloat(i) + 0.5) / 6)
            context.stroke(line, with: .color(accent.opacity(0.032)), lineWidth: 7)
            context.stroke(line, with: .color(accent.opacity(0.046)), lineWidth: 1.2)
        }
        guard phase > 0 && phase < 1 else { return }
        let light = min(1, phase / 0.16) * min(1, (1 - phase) / 0.32)
        let x = 26 - (width + 52) * phase
        let center = CGPoint(x: x, y: -18)
        let glow = Gradient(colors: [accent.opacity(0.19 * light), accent.opacity(0)])
        let area = CGRect(x: x - 43, y: -61, width: 86, height: 86)
        context.fill(Path(ellipseIn: area), with: .radialGradient(glow, center: center, startRadius: 0, endRadius: 43))
        let front = fold(x)
        context.stroke(front, with: .color(accent.opacity(0.065 * light)), lineWidth: 24)
        context.stroke(front, with: .color(accent.opacity(0.075 * light)), lineWidth: 13)
        context.stroke(fold(x + 9), with: .color(accent.opacity(0.15 * light)), lineWidth: 4)
    }
}
