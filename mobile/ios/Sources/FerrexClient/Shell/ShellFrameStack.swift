import SwiftUI
import FerrexDesign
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
    /// A committed swipe is animating out; nothing below takes taps until it lands.
    @State private var committing = false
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
                        .clipped()
                        // Behind the status bar too, where no header stands above the pages.
                        .background { FerrexGround(pictured: !layer.route.bringsArtwork) }
                        .modifier(PageSlide(distance: offset(layer, width: width)).ignoredByLayout())
                        .overlay {
                            if !layer.isTop {
                                Color.black.opacity(belowShade(width: width)).ignoresSafeArea().allowsHitTesting(false)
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
            .allowsHitTesting(!committing)
        }
        // A drag the strip never finished (the strip left mid-drag, the frame
        // changed, the gesture was cancelled) must not leave the frame offset.
        .onChange(of: armed) { _, _ in if !committing { drag = 0 } }
        .onChange(of: view.top.id) { _, _ in if !committing { drag = 0 } }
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
                guard !committing else { return }
                // A mostly vertical drag is not Back.
                let horizontal = abs(value.translation.width) >= abs(value.translation.height)
                drag = horizontal ? min(max(0, value.translation.width), width) : 0
            }
            .onEnded { value in
                guard !committing else { return }
                let horizontal = abs(value.translation.width) >= abs(value.translation.height)
                let commit = horizontal
                    && (value.translation.width > width * 0.35 || value.predictedEndTranslation.width > width * 0.6)
                guard commit else {
                    withAnimation(reduceMotion ? nil : .easeOut(duration: 0.2)) { drag = 0 }
                    return
                }
                // Back goes only to the frame the swipe started on: Rust's Back carries
                // no caller token, so a tap that changed the top meanwhile wins.
                let caller = model.view.caller
                let playback = model.view.playback
                guard !reduceMotion else {
                    drag = 0
                    model.back(.system)
                    return
                }
                committing = true
                withAnimation(.easeOut(duration: 0.18)) {
                    drag = width
                } completion: {
                    committing = false
                    drag = 0
                    if model.view.caller == caller, model.view.playback == playback {
                        model.back(.system)
                    }
                }
            }
    }
}

/// Moves a page as it stands. An offset would place it anew, and then its ground would no
/// longer reach the edge of the screen beside the notch.
private struct PageSlide: GeometryEffect {
    var distance: CGFloat

    var animatableData: CGFloat {
        get { distance }
        set { distance = newValue }
    }

    func effectValue(size: CGSize) -> ProjectionTransform {
        ProjectionTransform(CGAffineTransform(translationX: distance, y: 0))
    }
}

/// One frame the stack draws.
struct ShellFrameLayer {
    let frame: NavFrame
    let route: ShellRoute
    let isTop: Bool
}

extension PhoneShellModel {
    /// VoiceOver's escape gesture: a root surface's own page first (Account's
    /// settings stack), then system Back when the swipe would do anything.
    func escapeBack() -> Bool {
        if view.playback == nil, view.top.surface == .root, rootStack?.popPage(of: view.destination) == true {
            return true
        }
        guard ShellBackAffordance.edgeSwipe(backAction(.system)) != nil else { return false }
        back(.system)
        return true
    }
}
