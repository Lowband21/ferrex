import SwiftUI

/// The shipped motion durations (`motion.*`).
public enum FerrexMotionKind: CaseIterable, Sendable {
    /// Selection and focus changes.
    case focus
    /// Surfaces appearing: toasts, sheets' content, state changes.
    case surface
    /// Artwork fading in once loaded.
    case posterReveal

    public var milliseconds: Int {
        switch self {
        case .focus: FerrexTokens.motionFocus
        case .surface: FerrexTokens.motionSurface
        case .posterReveal: FerrexTokens.motionPosterReveal
        }
    }

    /// The duration in seconds, as SwiftUI animations take it.
    public var seconds: Double { Double(milliseconds) / 1000 }
}

/// Animation that honours Reduce Motion: with it on there is no animation and
/// no movement, only the end state (or a plain fade where a transition needs one).
public enum FerrexMotion {
    /// The animation for a kind, or nil under Reduce Motion.
    public static func animation(_ kind: FerrexMotionKind, reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: kind.seconds)
    }

    /// An edge-anchored entrance (toasts, banners); a plain fade under Reduce Motion.
    public static func transition(from edge: Edge, reduceMotion: Bool) -> AnyTransition {
        reduceMotion ? .opacity : .move(edge: edge).combined(with: .opacity)
    }
}

extension View {
    /// Animates changes to `value` with a shipped duration, or not at all under
    /// Reduce Motion.
    public func ferrexAnimation<Value: Equatable>(_ kind: FerrexMotionKind, value: Value) -> some View {
        modifier(FerrexAnimationModifier(kind: kind, value: value))
    }
}

struct FerrexAnimationModifier<Value: Equatable>: ViewModifier {
    let kind: FerrexMotionKind
    let value: Value
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.animation(FerrexMotion.animation(kind, reduceMotion: reduceMotion), value: value)
    }
}
