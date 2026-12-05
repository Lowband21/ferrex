import CoreGraphics

/// The shipped spacing scale (`space.*`), in points.
public enum FerrexSpace {
    public static let none = CGFloat(FerrexTokens.spaceNone)
    public static let xxs = CGFloat(FerrexTokens.spaceXxs)
    public static let xs = CGFloat(FerrexTokens.spaceXs)
    public static let sm = CGFloat(FerrexTokens.spaceSm)
    public static let md = CGFloat(FerrexTokens.spaceMd)
    public static let lg = CGFloat(FerrexTokens.spaceLg)
    public static let xl = CGFloat(FerrexTokens.spaceXl)
    public static let xxl = CGFloat(FerrexTokens.spaceXxl)
    public static let xxxl = CGFloat(FerrexTokens.spaceXxxl)
    /// Screen margins on a phone.
    public static let screenHorizontal = CGFloat(FerrexTokens.spaceScreenPhoneHorizontal)
    public static let screenVertical = CGFloat(FerrexTokens.spaceScreenPhoneVertical)
    /// The gap between cards in a rail or grid (Android's 10 dp).
    public static let cardGap: CGFloat = 10
}

/// Corner radii (`radius.*`). Decorative containers are flat (`card` is 0):
/// only controls that need a shape (dialogs, pickers, pills) are rounded.
public enum FerrexRadius {
    /// Decorative containers and status bands: square.
    public static let card = CGFloat(FerrexTokens.radiusCard)
    public static let control = CGFloat(FerrexTokens.radiusControl)
    public static let focusSurface = CGFloat(FerrexTokens.radiusFocusSurface)
    /// Sheets, dialogs and pickers.
    public static let dialogPicker = CGFloat(FerrexTokens.radiusDialogPicker)
    public static let pill = CGFloat(FerrexTokens.radiusPill)
    /// Artwork corners on phone cards (Android's 4 dp; untokened).
    public static let artwork: CGFloat = 4
}

/// Fixed sizes the components share.
public enum FerrexMetrics {
    /// The minimum touch target (`grid.dense.phone.min_interactive_size`, 48),
    /// larger than iOS's 44 pt guideline.
    public static let minimumTouchTarget = CGFloat(FerrexTokens.gridDensePhoneMinInteractiveSize)
    /// The phone shell's header and bar cell height (Android's 40 dp bars).
    public static let barHeight: CGFloat = 40
    /// Icon glyph size inside an icon button (Android's 20 dp icons).
    public static let iconSize: CGFloat = 20
    /// Hairline rules and dividers.
    public static let hairline: CGFloat = 1
    /// The selection rule under a selected tab or cell.
    public static let selectionRule: CGFloat = 2
    /// The progress strip under artwork.
    public static let progressStrip: CGFloat = 2
}

/// Poster artwork geometry (`poster.*`).
public enum FerrexPosterMetrics {
    /// Width over height, 2:3.
    public static let aspectRatio = CGFloat(FerrexTokens.posterAspectRatio)
    /// Backdrop and still artwork, 16:9.
    public static let backdropAspectRatio: CGFloat = 16.0 / 9.0
    /// The phone poster width (`poster.width`; Android mobile's `PosterWidth`).
    public static let width = CGFloat(FerrexTokens.posterWidth)
    public static let compactWidth = CGFloat(FerrexTokens.posterPhoneCompactWidth)
    public static let gridMinimum = CGFloat(FerrexTokens.posterPhoneGridMin)
}

/// The dense full-library grid (Android `DenseLibraryGridSpec`): columns,
/// visible rows and content height for a size.
public struct FerrexDenseGridSpec: Equatable, Sendable {
    public let minimumCellWidth: CGFloat
    public let horizontalSpacing: CGFloat
    public let verticalSpacing: CGFloat
    public let horizontalPadding: CGFloat
    public let verticalPadding: CGFloat
    public let cardMinimumHeight: CGFloat
    public let minimumInteractiveSize: CGFloat

    /// The phone grid, from the `grid.dense.phone.*` tokens.
    public static let phone = FerrexDenseGridSpec(
        minimumCellWidth: CGFloat(FerrexTokens.gridDensePhoneMinCellWidth),
        horizontalSpacing: CGFloat(FerrexTokens.gridDensePhoneHorizontalSpacing),
        verticalSpacing: FerrexSpace.sm,
        horizontalPadding: FerrexSpace.none,
        verticalPadding: FerrexSpace.xs,
        cardMinimumHeight: CGFloat(FerrexTokens.gridDensePhoneCardMinHeight),
        minimumInteractiveSize: CGFloat(FerrexTokens.gridDensePhoneMinInteractiveSize))

    /// The phone grid's maximum height in compact and expanded windows.
    public static let phoneCompactMaximumHeight = CGFloat(FerrexTokens.gridDensePhoneCompactMaxHeight)
    public static let phoneExpandedMaximumHeight = CGFloat(FerrexTokens.gridDensePhoneExpandedMaxHeight)

    /// Columns that fit a width; at least one.
    public func columns(for width: CGFloat) -> Int {
        let content = max(Self.finite(width) - horizontalPadding * 2, minimumCellWidth)
        return max(1, Int(((content + horizontalSpacing) / (minimumCellWidth + horizontalSpacing)).rounded(.down)))
    }

    /// Whole rows that fit a height; zero when none do.
    public func visibleRows(for height: CGFloat) -> Int {
        let content = max(Self.finite(height) - verticalPadding * 2, 0)
        return max(0, Int(((content + verticalSpacing) / (cardMinimumHeight + verticalSpacing)).rounded(.down)))
    }

    /// The content height of a number of rows, padding included.
    public func height(forRows rows: Int) -> CGFloat {
        let rows = max(rows, 0)
        guard rows > 0 else { return verticalPadding * 2 }
        return verticalPadding * 2 + cardMinimumHeight * CGFloat(rows) + verticalSpacing * CGFloat(rows - 1)
    }

    private static func finite(_ value: CGFloat) -> CGFloat {
        value.isFinite && value > 0 ? value : 0
    }
}

/// Phone layout from the measured window and the text scale (Android
/// `FerrexLayoutPolicy`): short windows shrink artwork, never type or touch
/// targets; larger text widens cards so titles keep their lines.
public struct FerrexLayoutPolicy: Equatable, Sendable {
    public let width: CGFloat
    public let height: CGFloat
    /// `FerrexDynamicType.textScale`, never below 1.
    public let textScale: CGFloat

    public init(width: CGFloat, height: CGFloat, textScale: CGFloat) {
        self.width = width
        self.height = height
        self.textScale = max(textScale, 1)
    }

    /// Landscape phones and other windows under 480 pt tall.
    public var isShortHeight: Bool { height < 480 }
    public var posterMinimum: CGFloat { (isShortHeight ? 104 : 112) * textScale }
    public var detailPosterWidth: CGFloat { isShortHeight ? 88 : (width >= 700 ? 168 : 112) }
    public var showsInlineSynopsis: Bool { width >= 700 && !isShortHeight }
    public var detailTextMinimum: CGFloat { 200 * textScale }
    /// Whether the detail title stacks under the poster instead of beside it.
    public var stacksDetailIdentity: Bool { width < detailPosterWidth + detailTextMinimum + 36 }

    /// Grid columns: posters, or wide cards (at least 360 pt each).
    public func columns(wide: Bool = false, gap: CGFloat = FerrexSpace.cardGap) -> Int {
        let minimum = wide ? 360 * textScale : posterMinimum
        return max(1, Int(((width + gap) / (minimum + gap)).rounded(.down)))
    }

    /// A rail card's width: the grid column width, capped so large windows keep
    /// bounded artwork.
    public func railCardWidth(gap: CGFloat = FerrexSpace.cardGap) -> CGFloat {
        let count = CGFloat(columns(gap: gap))
        return min((width - gap * (count - 1)) / count, 196 * textScale)
    }
}
