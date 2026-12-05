import SwiftUI

/// One text style at the default Dynamic Type setting: size, line height and
/// tracking in points, weight on Inter's 100...900 axis, and the curve it
/// scales along.
public struct FerrexTypeStyle: Hashable, Sendable {
    public var size: CGFloat
    public var lineHeight: CGFloat
    public var weight: Double
    public var tracking: CGFloat
    public var curve: FerrexTypeCurve

    public init(size: CGFloat, lineHeight: CGFloat, weight: Double = FerrexWeight.regular,
                tracking: CGFloat = 0, curve: FerrexTypeCurve) {
        self.size = size
        self.lineHeight = lineHeight
        self.weight = weight
        self.tracking = tracking
        self.curve = curve
    }

    /// The same style at another weight.
    public func withWeight(_ weight: Double) -> FerrexTypeStyle {
        var copy = self
        copy.weight = weight
        return copy
    }

    /// A shipped `font.size.*` token as a style. Line height is 1.4 times the
    /// size (the tokens carry none).
    public static func token(_ size: FerrexTokenSize, weight: Double = FerrexWeight.regular) -> FerrexTypeStyle {
        FerrexTypeStyle(size: size.points, lineHeight: (size.points * 1.4).rounded(), weight: weight, curve: size.curve)
    }
}

/// Weights on Inter's axis, as Android's Compose `FontWeight` values.
public enum FerrexWeight {
    public static let regular: Double = 400
    public static let medium: Double = 500
    /// The card-title weight Android draws between Medium and SemiBold.
    public static let mediumSemibold: Double = 550
    public static let semibold: Double = 600
    public static let bold: Double = 700
}

/// The shipped `font.size.*` scale. Android's phone app does not read these in
/// production (only its preview seam does): its type comes from the role table
/// in `FerrexTextRole`. They are here for surfaces shared with the desktop player.
public enum FerrexTokenSize: CaseIterable, Sendable {
    case min, micro, small, caption, body, bodyLarge, subtitle, title, titleLarge, display

    public var points: CGFloat {
        switch self {
        case .min: CGFloat(FerrexTokens.fontSizeMin)
        case .micro: CGFloat(FerrexTokens.fontSizeMicro)
        case .small: CGFloat(FerrexTokens.fontSizeSmall)
        case .caption: CGFloat(FerrexTokens.fontSizeCaption)
        case .body: CGFloat(FerrexTokens.fontSizeBody)
        case .bodyLarge: CGFloat(FerrexTokens.fontSizeBodyLg)
        case .subtitle: CGFloat(FerrexTokens.fontSizeSubtitle)
        case .title: CGFloat(FerrexTokens.fontSizeTitle)
        case .titleLarge: CGFloat(FerrexTokens.fontSizeTitleLg)
        case .display: CGFloat(FerrexTokens.fontSizeDisplay)
        }
    }

    var curve: FerrexTypeCurve {
        switch self {
        case .min, .micro: .caption2
        case .small: .caption1
        case .caption: .subheadline
        case .body: .callout
        case .bodyLarge: .body
        case .subtitle: .title3
        case .title: .title2
        case .titleLarge: .title1
        case .display: .largeTitle
        }
    }
}

/// The text roles the client uses: Android's Material type scale as
/// `FerrexTheme` defines it, plus the phone media-card roles its components
/// set inline. Components and slices pick a role, never a size.
public enum FerrexTextRole: CaseIterable, Sendable {
    case displayLarge, displayMedium, displaySmall
    case headlineLarge, headlineMedium, headlineSmall
    case titleLarge, titleMedium, titleSmall
    case bodyLarge, bodyMedium, bodySmall
    case labelLarge, labelMedium, labelSmall
    /// Poster card title (12/16, weight 550).
    case cardTitle
    /// Poster card subtitle and metadata (11/15).
    case cardCopy
    /// Rail and shelf header (17/24 semibold).
    case railTitle
    /// Continue-watching card title (13/18.2, weight 550).
    case continueTitle
    /// Continue-watching card copy (12/16.8).
    case continueCopy
    /// Wide media card title (17/21 semibold).
    case wideTitle

    public var style: FerrexTypeStyle {
        switch self {
        case .displayLarge: FerrexTypeStyle(size: 48, lineHeight: 56, weight: FerrexWeight.bold, tracking: -0.8, curve: .largeTitle)
        case .displayMedium: FerrexTypeStyle(size: 42, lineHeight: 50, weight: FerrexWeight.bold, tracking: -0.5, curve: .largeTitle)
        case .displaySmall: FerrexTypeStyle(size: 34, lineHeight: 42, weight: FerrexWeight.bold, tracking: -0.25, curve: .largeTitle)
        case .headlineLarge: FerrexTypeStyle(size: 30, lineHeight: 38, weight: FerrexWeight.bold, curve: .title1)
        case .headlineMedium: FerrexTypeStyle(size: 26, lineHeight: 34, weight: FerrexWeight.semibold, curve: .title1)
        case .headlineSmall: FerrexTypeStyle(size: 22, lineHeight: 30, weight: FerrexWeight.semibold, curve: .title2)
        case .titleLarge: FerrexTypeStyle(size: 20, lineHeight: 28, weight: FerrexWeight.semibold, curve: .title3)
        case .titleMedium: FerrexTypeStyle(size: 16, lineHeight: 24, weight: FerrexWeight.semibold, curve: .callout)
        case .titleSmall: FerrexTypeStyle(size: 14, lineHeight: 20, weight: FerrexWeight.semibold, curve: .subheadline)
        case .bodyLarge: FerrexTypeStyle(size: 16, lineHeight: 24, curve: .callout)
        case .bodyMedium: FerrexTypeStyle(size: 14, lineHeight: 21, curve: .subheadline)
        case .bodySmall: FerrexTypeStyle(size: 12, lineHeight: 18, curve: .caption1)
        case .labelLarge: FerrexTypeStyle(size: 14, lineHeight: 20, weight: FerrexWeight.semibold, curve: .subheadline)
        case .labelMedium: FerrexTypeStyle(size: 12, lineHeight: 16, weight: FerrexWeight.semibold, curve: .caption1)
        case .labelSmall: FerrexTypeStyle(size: 11, lineHeight: 14, weight: FerrexWeight.medium, curve: .caption2)
        case .cardTitle: FerrexTypeStyle(size: 12, lineHeight: 16, weight: FerrexWeight.mediumSemibold, curve: .caption1)
        case .cardCopy: FerrexTypeStyle(size: 11, lineHeight: 15, weight: FerrexWeight.medium, curve: .caption2)
        case .railTitle: FerrexTypeStyle(size: 17, lineHeight: 24, weight: FerrexWeight.semibold, curve: .headline)
        case .continueTitle: FerrexTypeStyle(size: 13, lineHeight: 18.2, weight: FerrexWeight.mediumSemibold, curve: .footnote)
        case .continueCopy: FerrexTypeStyle(size: 12, lineHeight: 16.8, curve: .caption1)
        case .wideTitle: FerrexTypeStyle(size: 17, lineHeight: 21, weight: FerrexWeight.semibold, curve: .headline)
        }
    }
}

/// A style resolved for one Dynamic Type and Bold Text setting.
public struct FerrexResolvedType: Equatable, Sendable {
    public let pointSize: CGFloat
    public let lineHeight: CGFloat
    public let weight: Double
    public let tracking: CGFloat
}

public enum FerrexTypography {
    /// Bold Text raises every weight by this much on the axis (Regular draws
    /// as SemiBold), capped at the axis maximum.
    public static let boldTextWeightIncrease: Double = 200

    /// The size, line height, weight and tracking a style renders at. Line
    /// height and tracking scale with the size, so the style's proportions hold.
    @MainActor
    public static func resolve(_ style: FerrexTypeStyle, dynamicTypeSize: DynamicTypeSize, boldText: Bool) -> FerrexResolvedType {
        let pointSize = FerrexDynamicType.pointSize(style.size, curve: style.curve, dynamicTypeSize: dynamicTypeSize)
        let ratio = style.size > 0 ? pointSize / style.size : 1
        return FerrexResolvedType(pointSize: pointSize,
                                  lineHeight: style.lineHeight * ratio,
                                  weight: weight(style.weight, boldText: boldText),
                                  tracking: style.tracking * ratio)
    }

    /// A weight under the Bold Text accessibility setting.
    public static func weight(_ weight: Double, boldText: Bool) -> Double {
        FerrexTypeface.clampedWeight(boldText ? weight + boldTextWeightIncrease : weight)
    }
}
