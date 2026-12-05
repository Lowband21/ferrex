import SwiftUI

extension View {
    /// Sets text in a client role: Inter at the role's weight, scaled for the
    /// current Dynamic Type setting (never below the legibility floor), heavier
    /// under Bold Text, with the role's line height and tracking.
    public func ferrexFont(_ role: FerrexTextRole) -> some View {
        modifier(FerrexFontModifier(style: role.style))
    }

    /// Sets text in an explicit style (a role variant or a shipped token size).
    public func ferrexFont(_ style: FerrexTypeStyle) -> some View {
        modifier(FerrexFontModifier(style: style))
    }
}

struct FerrexFontModifier: ViewModifier {
    let style: FerrexTypeStyle
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.legibilityWeight) private var legibilityWeight

    func body(content: Content) -> some View {
        let resolved = FerrexTypography.resolve(style, dynamicTypeSize: dynamicTypeSize,
                                                boldText: legibilityWeight == .bold)
        let natural = FerrexTypeface.naturalLineHeight(size: resolved.pointSize, weight: resolved.weight)
        return content
            .font(FerrexTypeface.font(size: resolved.pointSize, weight: resolved.weight))
            .lineSpacing(max(0, resolved.lineHeight - natural))
            .tracking(resolved.tracking)
    }
}
