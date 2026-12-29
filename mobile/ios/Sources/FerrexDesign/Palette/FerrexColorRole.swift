import SwiftUI

/// Every color the product client paints with, by role.
///
/// The Android app is dark-only (one `darkColorScheme`, no light scheme, no
/// dynamic color), so this palette has exactly one appearance and the app
/// runs in dark mode. Roles are named after their Android source:
/// - browse identity: `ModernBrowseTheme` (the phone shell, Browse, Home, Detail);
/// - signal palette: `FerrexDesignTokens.Palette`;
/// - scheme roles: the Material roles `FerrexTheme` builds from both;
/// - derived roles: values Android computes from the others.
///
/// A role's color can change while the app runs (see `FerrexLook`). Use
/// `Color.ferrex(.accent)` or `.foregroundStyle(.ferrex(.muted))` where it is
/// drawn, and keep no color in a stored property.
public enum FerrexColorRole: Int, CaseIterable, Sendable {
    // Browse identity (ModernBrowseTheme).
    /// Shell and browse canvas.
    case canvas
    /// Navigation drawer and bars.
    case drawer
    /// Primary text on the canvas.
    case text
    /// Secondary text and inactive icons.
    case muted
    /// What is chosen, focused or a link. Android's `Teal`/`SignalCyan`.
    case accent
    /// How much and how far: progress bars, sliders and switches.
    case progress
    /// What is left of a progress bar or a slider.
    case track
    /// Copper, reserved for explicit playback actions.
    case playAction
    /// Words and signs on the play action.
    case onPlayAction
    /// Details action and container fill.
    case detailsAction
    /// Rail and card dividers.
    case line
    /// A card and its border.
    case card
    case cardLine
    /// A box that stands out from the page, and one that stands out from a card.
    case panel
    case raised
    case badgeLine
    /// The mark of what nobody has seen yet.
    case unseen
    /// The header, its cells and the rule between them.
    case header
    case headerCell
    case headerChosen
    case headerContext
    case headerRule
    case signIn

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

    /// Modal drawer scrim: black at 47 %, not a token.
    case drawerScrim

    /// The role's color right now.
    public var argb: FerrexARGB { FerrexLook.current.palette[self] }

    /// The role's SwiftUI color right now.
    public var color: Color { argb.color }

    /// Works out the role's color. `token` gives the color of a token by its name and
    /// shipped value.
    func resolve(_ token: (_ name: String, _ shipped: UInt32) -> FerrexARGB) -> FerrexARGB {
        typealias Key = FerrexTokens.Keys
        return switch self {
        case .canvas: token(Key.colorBrowseCanvas, FerrexTokens.colorBrowseCanvas)
        case .drawer: token(Key.colorBrowseDrawer, FerrexTokens.colorBrowseDrawer)
        case .text: token(Key.colorBrowseText, FerrexTokens.colorBrowseText)
        case .muted: token(Key.colorBrowseMuted, FerrexTokens.colorBrowseMuted)
        case .accent: token(Key.colorAccent, FerrexTokens.colorAccent)
        case .progress: token(Key.colorBrowseProgress, FerrexTokens.colorBrowseProgress)
        case .track: token(Key.colorBrowseTrack, FerrexTokens.colorBrowseTrack)
        case .playAction: token(Key.colorBrowsePlayAction, FerrexTokens.colorBrowsePlayAction)
        case .onPlayAction: token(Key.colorBrowseOnPlayAction, FerrexTokens.colorBrowseOnPlayAction)
        case .detailsAction: token(Key.colorBrowseDetailsAction, FerrexTokens.colorBrowseDetailsAction)
        case .line: token(Key.colorBrowseLine, FerrexTokens.colorBrowseLine)
        case .card: token(Key.colorBrowseCard, FerrexTokens.colorBrowseCard)
        case .cardLine: token(Key.colorBrowseCardLine, FerrexTokens.colorBrowseCardLine)
        case .panel: token(Key.colorBrowsePanel, FerrexTokens.colorBrowsePanel)
        case .raised: token(Key.colorBrowseRaised, FerrexTokens.colorBrowseRaised)
        case .badgeLine: token(Key.colorBrowseBadgeLine, FerrexTokens.colorBrowseBadgeLine)
        case .unseen: token(Key.colorBrowseUnseen, FerrexTokens.colorBrowseUnseen)
        case .header: token(Key.colorBrowseHeader, FerrexTokens.colorBrowseHeader)
        case .headerCell: token(Key.colorBrowseHeaderCell, FerrexTokens.colorBrowseHeaderCell)
        case .headerChosen: token(Key.colorBrowseHeaderChosen, FerrexTokens.colorBrowseHeaderChosen)
        case .headerContext: token(Key.colorBrowseHeaderContext, FerrexTokens.colorBrowseHeaderContext)
        case .headerRule: token(Key.colorBrowseHeaderRule, FerrexTokens.colorBrowseHeaderRule)
        case .signIn: token(Key.colorBrowseSignIn, FerrexTokens.colorBrowseSignIn)
        case .background: token(Key.colorBackground, FerrexTokens.colorBackground)
        case .surface: token(Key.colorSurface, FerrexTokens.colorSurface)
        case .slateBlack: token(Key.colorSlateBlack, FerrexTokens.colorSlateBlack)
        case .slateSurface: token(Key.colorSlateSurface, FerrexTokens.colorSlateSurface)
        case .slateElevated: token(Key.colorSlateElevated, FerrexTokens.colorSlateElevated)
        case .slateLine: token(Key.colorSlateLine, FerrexTokens.colorSlateLine)
        case .textPrimary: token(Key.colorTextPrimary, FerrexTokens.colorTextPrimary)
        case .textSecondary: token(Key.colorTextSecondary, FerrexTokens.colorTextSecondary)
        case .textMuted: token(Key.colorTextMuted, FerrexTokens.colorTextMuted)
        case .signalCyanDim: token(Key.colorSignalCyanDim, FerrexTokens.colorSignalCyanDim)
        case .signalBlue: token(Key.colorSignalBlue, FerrexTokens.colorSignalBlue)
        case .privateViolet: token(Key.colorPrivateViolet, FerrexTokens.colorPrivateViolet)
        case .privateVioletDim: token(Key.colorPrivateVioletDim, FerrexTokens.colorPrivateVioletDim)
        case .success: token(Key.colorStatusSuccess, FerrexTokens.colorStatusSuccess)
        case .warning: token(Key.colorStatusWarning, FerrexTokens.colorStatusWarning)
        case .error: token(Key.colorStatusError, FerrexTokens.colorStatusError)
        case .errorDim: token(Key.colorStatusErrorDim, FerrexTokens.colorStatusErrorDim)
        case .posterScrim: token(Key.colorPosterScrim, FerrexTokens.colorPosterScrim)
        case .posterFallback: token(Key.colorPosterFallback, FerrexTokens.colorPosterFallback)
        case .focusWash: token(Key.colorWashFocus, FerrexTokens.colorWashFocus)
        case .violetWash: token(Key.colorWashViolet, FerrexTokens.colorWashViolet)
        case .outline: Self.muted.resolve(token).withOpacity(0.5)
        case .scrim: Self.canvas.resolve(token).withOpacity(0.8)
        case .headerDivider: Self.muted.resolve(token).withOpacity(0.24).composited(over: Self.canvas.resolve(token))
        case .selectionWash: Self.accent.resolve(token).withOpacity(0.12)
        case .disabledContent: Self.text.resolve(token).withOpacity(FerrexTokens.alphaStatusDisabledContent)
        case .disabledContainer: Self.text.resolve(token).withOpacity(FerrexTokens.alphaStatusDisabledContainer)
        case .disabledMuted: Self.muted.resolve(token).withOpacity(0.4)
        case .drawerScrim: FerrexARGB(0xFF00_0000).withOpacity(0.47)
        }
    }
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
