import SwiftUI
import FerrexDesign

/// The detail slice's colors, by FerrexDesign role (`FerrexColorRole`).
enum DetailPalette {
    static var canvas: Color { FerrexColorRole.canvas.color }
    static var raised: Color { FerrexColorRole.drawer.color }
    static var text: Color { FerrexColorRole.text.color }
    static var muted: Color { FerrexColorRole.muted.color }
    static var line: Color { FerrexColorRole.slateLine.color }
    static var accent: Color { FerrexColorRole.accent.color }
    static var progress: Color { FerrexColorRole.progress.color }
    static var play: Color { FerrexColorRole.playAction.color }
    static var success: Color { FerrexColorRole.success.color }
    static var warning: Color { FerrexColorRole.warning.color }
    static var danger: Color { FerrexColorRole.error.color }
    static var artFallback: Color { FerrexColorRole.posterFallback.color }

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
