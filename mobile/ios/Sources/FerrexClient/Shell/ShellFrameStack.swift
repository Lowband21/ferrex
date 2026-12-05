import SwiftUI
import FerrexPresentationCore

/// The current destination's stack, as Rust keeps it: the frame on top, keyed by
/// its frame identity so a returning frame is the same view, with the
/// interactive leading-edge swipe as system Back (SHELL-03) over the layers the
/// shell owns (`ShellBackAffordance.armsEdgeStrip`). While the swipe would pop,
/// the frame below follows the finger under the top one, as iOS's own back swipe
/// does; it is otherwise not built. Reduce Motion drops the slide.
struct ShellFrameStack: View {
    let model: PhoneShellModel
    @State private var drag: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let view = model.view
        let system = model.backAction(.system)
        let armed = ShellBackAffordance.armsEdgeStrip(system)
        GeometryReader { geometry in
            let width: CGFloat = max(geometry.size.width, 1)
            ZStack(alignment: .topLeading) {
                ForEach(layers(view, system: system), id: \.frame.id) { layer in
                    ShellContent(route: layer.route)
                        .frame(width: geometry.size.width, height: geometry.size.height)
                        .offset(x: offset(layer, width: width))
                        .overlay {
                            if !layer.isTop {
                                Color.black.opacity(belowShade(width: width)).allowsHitTesting(false)
                            }
                        }
                        .allowsHitTesting(layer.isTop)
                        .accessibilityHidden(!layer.isTop)
                        .zIndex(layer.isTop ? 1 : 0)
                }
                if armed {
                    Color.clear
                        .frame(width: 16)
                        .frame(maxHeight: .infinity)
                        .contentShape(Rectangle())
                        .gesture(edgeSwipe(width: width))
                        .accessibilityHidden(true)
                        .zIndex(2)
                }
            }
            .clipped()
        }
    }

    /// The top frame follows the finger; the frame below slides in from a third of the way back.
    private func offset(_ layer: ShellFrameLayer, width: CGFloat) -> CGFloat {
        layer.isTop ? drag : (drag - width) * 0.3
    }

    /// The frame below darkens less as the top one slides away.
    private func belowShade(width: CGFloat) -> Double {
        let remaining: CGFloat = 1 - drag / width
        return Double(remaining) * 0.3
    }

    private func layers(_ view: NavView, system: BackAction) -> [ShellFrameLayer] {
        let top = ShellFrameLayer(frame: view.top, route: ShellRoute(view), isTop: true)
        guard drag > 0, system == .popFrame, let below = view.below else { return [top] }
        return [ShellFrameLayer(frame: below, route: ShellRoute(frame: below), isTop: false), top]
    }

    private func edgeSwipe(width: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 10, coordinateSpace: .local)
            .onChanged { value in
                drag = min(max(0, value.translation.width), width)
            }
            .onEnded { value in
                let commit = value.translation.width > width * 0.35 || value.predictedEndTranslation.width > width * 0.6
                guard commit else {
                    withAnimation(reduceMotion ? nil : .easeOut(duration: 0.2)) { drag = 0 }
                    return
                }
                guard !reduceMotion else {
                    drag = 0
                    model.back(.system)
                    return
                }
                withAnimation(.easeOut(duration: 0.18)) {
                    drag = width
                } completion: {
                    drag = 0
                    model.back(.system)
                }
            }
    }
}

/// One frame the stack draws.
struct ShellFrameLayer {
    let frame: NavFrame
    let route: ShellRoute
    let isTop: Bool
}

extension PhoneShellModel {
    /// VoiceOver's escape gesture: system Back, when the swipe would do anything.
    func escapeBack() -> Bool {
        guard ShellBackAffordance.edgeSwipe(backAction(.system)) != nil else { return false }
        back(.system)
        return true
    }
}
