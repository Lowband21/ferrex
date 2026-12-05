import SwiftUI

extension Color {
    /// A color from a shipped ARGB token (`FerrexTokens.color*`): alpha in the
    /// high byte, then red, green and blue, in sRGB.
    public init(ferrexARGB argb: UInt32) {
        self.init(.sRGB,
                  red: Double((argb >> 16) & 0xFF) / 255,
                  green: Double((argb >> 8) & 0xFF) / 255,
                  blue: Double(argb & 0xFF) / 255,
                  opacity: Double(argb >> 24) / 255)
    }
}
