import SwiftUI
import FerrexDesign

/// The detail slice's colors, by FerrexDesign role (`FerrexColorRole`).
enum DetailPalette {
    static let canvas = FerrexColorRole.canvas.color
    static let raised = FerrexColorRole.drawer.color
    static let text = FerrexColorRole.text.color
    static let muted = FerrexColorRole.muted.color
    static let line = FerrexColorRole.slateLine.color
    static let accent = FerrexColorRole.accent.color
    static let play = FerrexColorRole.playAction.color
    static let success = FerrexColorRole.success.color
    static let warning = FerrexColorRole.warning.color
    static let danger = FerrexColorRole.error.color
    static let artFallback = FerrexColorRole.posterFallback.color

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
