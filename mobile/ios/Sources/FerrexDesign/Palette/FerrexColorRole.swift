import SwiftUI

/// Every color the product client paints with, by role.
///
/// The Android app is dark-only (one `darkColorScheme`, no light scheme, no
/// dynamic color), so this palette has exactly one appearance and the app
/// runs in dark mode. Roles are named after their Android source:
/// - browse identity: `ModernBrowseTheme` (the phone shell, Browse, Home, Detail);
/// - signal palette: `FerrexDesignTokens.Palette`;
/// - scheme roles: the Material roles `FerrexTheme` builds from both;
/// - derived and untokened roles: values Android computes or hard-codes
///   (see `FerrexUntokenedColors`).
///
/// Use `Color.ferrex(.accent)` or `.foregroundStyle(.ferrex(.muted))`.
public enum FerrexColorRole: String, CaseIterable, Sendable {
    // Browse identity (ModernBrowseTheme).
    /// Shell and browse canvas.
    case canvas
    /// Navigation drawer and bars.
    case drawer
    /// Primary text on the canvas.
    case text
    /// Secondary text and inactive icons.
    case muted
    /// Teal signal: selection, links, progress. Android's `Teal`/`SignalCyan`.
    case accent
    /// Copper, reserved for explicit playback actions.
    case playAction
    /// Details action and container fill.
    case detailsAction

    // Signal palette (FerrexDesignTokens.Palette).
    case background
    case surface
    case slateBlack
    case slateSurface
    case slateElevated
    case slateLine
    case textPrimary
    case textSecondary
    case textMuted
    case signalCyanDim
    case signalBlue
    case privateViolet
    case privateVioletDim
    case success
    case warning
    case error
    case errorDim
    case posterScrim
    case posterFallback
    case focusWash
    case violetWash

    // Derived from tokens the way Android derives them.
    /// Material `outline`: muted at 50 %.
    case outline
    /// Material `scrim`: canvas at 80 %.
    case scrim
    /// The opaque rule under and between header cells: muted at 24 % over the canvas.
    case headerDivider
    /// Selected header cell wash: accent at 12 %.
    case selectionWash
    /// Disabled content: Material `onSurface` (browse text) at `alpha.status.disabled_content`.
    case disabledContent
    /// Disabled container: Material `onSurface` (browse text) at `alpha.status.disabled_container`.
    case disabledContainer
    /// Disabled icon and label in bars and rows: muted at 40 %.
    case disabledMuted

    // Hard-coded on Android, not shipped as tokens (token gaps).
    /// Rail and card dividers.
    case mediaLine
    /// Progress strip track under artwork.
    case progressTrack
    /// Wide media card fill.
    case wideCardSurface
    /// Wide media card border.
    case wideCardBorder
    /// Modal drawer scrim: black at 47 %.
    case drawerScrim

    /// The role's color as shipped ARGB.
    public var argb: FerrexARGB {
        switch self {
        case .canvas: FerrexARGB(FerrexTokens.colorBrowseCanvas)
        case .drawer: FerrexARGB(FerrexTokens.colorBrowseDrawer)
        case .text: FerrexARGB(FerrexTokens.colorBrowseText)
        case .muted: FerrexARGB(FerrexTokens.colorBrowseMuted)
        case .accent: FerrexARGB(FerrexTokens.colorAccent)
        case .playAction: FerrexARGB(FerrexTokens.colorBrowsePlayAction)
        case .detailsAction: FerrexARGB(FerrexTokens.colorBrowseDetailsAction)
        case .background: FerrexARGB(FerrexTokens.colorBackground)
        case .surface: FerrexARGB(FerrexTokens.colorSurface)
        case .slateBlack: FerrexARGB(FerrexTokens.colorSlateBlack)
        case .slateSurface: FerrexARGB(FerrexTokens.colorSlateSurface)
        case .slateElevated: FerrexARGB(FerrexTokens.colorSlateElevated)
        case .slateLine: FerrexARGB(FerrexTokens.colorSlateLine)
        case .textPrimary: FerrexARGB(FerrexTokens.colorTextPrimary)
        case .textSecondary: FerrexARGB(FerrexTokens.colorTextSecondary)
        case .textMuted: FerrexARGB(FerrexTokens.colorTextMuted)
        case .signalCyanDim: FerrexARGB(FerrexTokens.colorSignalCyanDim)
        case .signalBlue: FerrexARGB(FerrexTokens.colorSignalBlue)
        case .privateViolet: FerrexARGB(FerrexTokens.colorPrivateViolet)
        case .privateVioletDim: FerrexARGB(FerrexTokens.colorPrivateVioletDim)
        case .success: FerrexARGB(FerrexTokens.colorStatusSuccess)
        case .warning: FerrexARGB(FerrexTokens.colorStatusWarning)
        case .error: FerrexARGB(FerrexTokens.colorStatusError)
        case .errorDim: FerrexARGB(FerrexTokens.colorStatusErrorDim)
        case .posterScrim: FerrexARGB(FerrexTokens.colorPosterScrim)
        case .posterFallback: FerrexARGB(FerrexTokens.colorPosterFallback)
        case .focusWash: FerrexARGB(FerrexTokens.colorWashFocus)
        case .violetWash: FerrexARGB(FerrexTokens.colorWashViolet)
        case .outline: FerrexColorRole.muted.argb.withOpacity(0.5)
        case .scrim: FerrexColorRole.canvas.argb.withOpacity(0.8)
        case .headerDivider: FerrexColorRole.muted.argb.withOpacity(0.24).composited(over: FerrexColorRole.canvas.argb)
        case .selectionWash: FerrexColorRole.accent.argb.withOpacity(0.12)
        case .disabledContent: FerrexColorRole.text.argb.withOpacity(FerrexTokens.alphaStatusDisabledContent)
        case .disabledContainer: FerrexColorRole.text.argb.withOpacity(FerrexTokens.alphaStatusDisabledContainer)
        case .disabledMuted: FerrexColorRole.muted.argb.withOpacity(0.4)
        case .mediaLine: FerrexUntokenedColors.mediaLine
        case .progressTrack: FerrexUntokenedColors.progressTrack
        case .wideCardSurface: FerrexUntokenedColors.wideCardSurface
        case .wideCardBorder: FerrexUntokenedColors.wideCardBorder
        case .drawerScrim: FerrexUntokenedColors.drawerScrim
        }
    }

    /// The role's SwiftUI color.
    public var color: Color { argb.color }
}

/// The Material color scheme Android's `FerrexTheme` installs, as roles. Only
/// the roles the phone app reads are listed; each names its source role.
///
/// Android reads background, surface and their content roles through
/// `FerrexDesignPreviewTokens.color(name, fallback)`, which returns the
/// fallback outside the debug preview host, so production uses the browse
/// identity (Canvas, Drawer, Text, Muted), never the slate preview tokens.
public enum FerrexSchemeRole: CaseIterable, Sendable {
    case primary, onPrimary, primaryContainer, onPrimaryContainer
    case secondary, onSecondary
    case background, onBackground, surface, onSurface, surfaceVariant, onSurfaceVariant
    case error, onError, errorContainer, onErrorContainer
    case outline, outlineVariant, scrim

    public var role: FerrexColorRole {
        switch self {
        case .primary: .accent
        case .onPrimary: .canvas
        case .primaryContainer: .detailsAction
        case .onPrimaryContainer: .text
        case .secondary: .muted
        case .onSecondary: .canvas
        case .background: .canvas
        case .onBackground: .text
        case .surface: .drawer
        case .onSurface: .text
        case .surfaceVariant: .detailsAction
        case .onSurfaceVariant: .muted
        case .error: .error
        case .onError: .slateBlack
        case .errorContainer: .errorDim
        case .onErrorContainer: .textPrimary
        case .outline: .outline
        case .outlineVariant: .detailsAction
        case .scrim: .scrim
        }
    }

    public var argb: FerrexARGB { role.argb }
    public var color: Color { role.color }
}

extension ShapeStyle where Self == Color {
    /// A palette role's color, as `Color.ferrex(.accent)` or as a shape style:
    /// `.foregroundStyle(.ferrex(.muted))`.
    public static func ferrex(_ role: FerrexColorRole) -> Color { role.color }
}
