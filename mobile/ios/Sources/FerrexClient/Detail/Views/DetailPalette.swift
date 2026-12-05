import SwiftUI
import FerrexDesign

/// The detail slice's colors, from the shipped tokens. Kept local and minimal
/// until the design system's palette lands; integration replaces it.
enum DetailPalette {
    static let canvas = Color(ferrexARGB: FerrexTokens.colorBrowseCanvas)
    static let raised = Color(ferrexARGB: FerrexTokens.colorBrowseDrawer)
    static let text = Color(ferrexARGB: FerrexTokens.colorBrowseText)
    static let muted = Color(ferrexARGB: FerrexTokens.colorBrowseMuted)
    static let line = Color(ferrexARGB: FerrexTokens.colorSlateLine)
    static let accent = Color(ferrexARGB: FerrexTokens.colorAccent)
    static let play = Color(ferrexARGB: FerrexTokens.colorBrowsePlayAction)
    static let success = Color(ferrexARGB: FerrexTokens.colorStatusSuccess)
    static let warning = Color(ferrexARGB: FerrexTokens.colorStatusWarning)
    static let danger = Color(ferrexARGB: FerrexTokens.colorStatusError)
    static let artFallback = Color(ferrexARGB: FerrexTokens.colorPosterFallback)

    static func tone(_ tone: DetailTone) -> Color {
        switch tone {
        case .neutral: text
        case .accent: accent
        case .success: success
        case .warning: warning
        case .muted: muted
        }
    }
}
