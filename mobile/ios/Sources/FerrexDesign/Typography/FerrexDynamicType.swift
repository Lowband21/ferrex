import SwiftUI
import UIKit

/// The Dynamic Type curve a style scales along: one of Apple's text styles,
/// chosen by size so a 12 pt label grows like Caption 1 and a 20 pt title
/// like Title 3.
public enum FerrexTypeCurve: CaseIterable, Sendable {
    case caption2, caption1, footnote, subheadline, callout, body, headline, title3, title2, title1, largeTitle

    var textStyle: UIFont.TextStyle {
        switch self {
        case .caption2: .caption2
        case .caption1: .caption1
        case .footnote: .footnote
        case .subheadline: .subheadline
        case .callout: .callout
        case .body: .body
        case .headline: .headline
        case .title3: .title3
        case .title2: .title2
        case .title1: .title1
        case .largeTitle: .largeTitle
        }
    }
}

/// Dynamic Type for fixed design sizes, with a legibility floor.
///
/// The shipped scale (`font.size.*`) includes 8 pt (`min`) and 10 pt (`micro`),
/// sizes the desktop player uses and that are not legible on a phone. No text
/// in the client renders below `legibilityFloor`, 11 pt, the size of iOS's
/// smallest text style (Caption 2 at the default setting): a smaller size is
/// raised to the floor first and then scales like any other, and no Dynamic
/// Type setting (including Extra Small) shrinks text below it.
public enum FerrexDynamicType {
    /// The smallest point size any client text renders at.
    public static let legibilityFloor: CGFloat = 11

    /// The point size for a design size at a Dynamic Type setting.
    @MainActor
    public static func pointSize(_ base: CGFloat, curve: FerrexTypeCurve, dynamicTypeSize: DynamicTypeSize) -> CGFloat {
        let raised = max(base, legibilityFloor)
        let traits = UITraitCollection(preferredContentSizeCategory: contentSizeCategory(dynamicTypeSize))
        let scaled = UIFontMetrics(forTextStyle: curve.textStyle).scaledValue(for: raised, compatibleWith: traits)
        return max(scaled, legibilityFloor)
    }

    /// How much body text grows at a setting (1 at the default, Large). Layout
    /// that reserves room for text (rails, grids) scales by this, the way
    /// Android's layout policy scales by the font scale.
    @MainActor
    public static func textScale(_ dynamicTypeSize: DynamicTypeSize) -> CGFloat {
        let reference: CGFloat = 17
        return pointSize(reference, curve: .body, dynamicTypeSize: dynamicTypeSize) / reference
    }

    /// UIKit's category for a SwiftUI Dynamic Type size.
    static func contentSizeCategory(_ size: DynamicTypeSize) -> UIContentSizeCategory {
        switch size {
        case .xSmall: return .extraSmall
        case .small: return .small
        case .medium: return .medium
        case .large: return .large
        case .xLarge: return .extraLarge
        case .xxLarge: return .extraExtraLarge
        case .xxxLarge: return .extraExtraExtraLarge
        case .accessibility1: return .accessibilityMedium
        case .accessibility2: return .accessibilityLarge
        case .accessibility3: return .accessibilityExtraLarge
        case .accessibility4: return .accessibilityExtraExtraLarge
        case .accessibility5: return .accessibilityExtraExtraExtraLarge
        @unknown default: return .large
        }
    }
}
