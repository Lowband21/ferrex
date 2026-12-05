import SwiftUI

/// One sRGB color as the shipped tokens store it: alpha in the high byte, then
/// red, green and blue.
///
/// The arithmetic matches Jetpack Compose's, which the Android app uses for
/// the roles it derives from tokens: `withOpacity` replaces the alpha (Compose
/// `copy(alpha =)`) and `composited(over:)` is Compose's `compositeOver`. Both
/// round each channel to 8 bits the way Compose packs an sRGB color.
public struct FerrexARGB: Hashable, Sendable, CustomStringConvertible {
    public let value: UInt32

    public init(_ value: UInt32) {
        self.value = value
    }

    public var alpha: UInt8 { UInt8(truncatingIfNeeded: value >> 24) }
    public var red: UInt8 { UInt8(truncatingIfNeeded: value >> 16) }
    public var green: UInt8 { UInt8(truncatingIfNeeded: value >> 8) }
    public var blue: UInt8 { UInt8(truncatingIfNeeded: value) }

    /// Alpha as a fraction, 0 (clear) to 1 (opaque).
    public var opacity: Double { Double(alpha) / 255 }

    /// The same color with its alpha replaced by `opacity` (clamped to 0...1).
    public func withOpacity(_ opacity: Double) -> FerrexARGB {
        FerrexARGB(red: red, green: green, blue: blue, alpha: Self.channel(opacity))
    }

    /// This color painted over `background` (source-over).
    public func composited(over background: FerrexARGB) -> FerrexARGB {
        let foregroundAlpha = opacity
        let backgroundAlpha = background.opacity
        let alpha = foregroundAlpha + backgroundAlpha * (1 - foregroundAlpha)
        func component(_ foreground: UInt8, _ back: UInt8) -> UInt8 {
            guard alpha > 0 else { return 0 }
            let mixed = (Double(foreground) / 255 * foregroundAlpha
                         + Double(back) / 255 * backgroundAlpha * (1 - foregroundAlpha)) / alpha
            return Self.channel(mixed)
        }
        return FerrexARGB(red: component(red, background.red),
                          green: component(green, background.green),
                          blue: component(blue, background.blue),
                          alpha: Self.channel(alpha))
    }

    /// The SwiftUI color, in sRGB.
    public var color: Color { Color(ferrexARGB: value) }

    public var description: String {
        "0x" + String(value, radix: 16, uppercase: true).leftPadded(to: 8)
    }

    init(red: UInt8, green: UInt8, blue: UInt8, alpha: UInt8) {
        value = UInt32(alpha) << 24 | UInt32(red) << 16 | UInt32(green) << 8 | UInt32(blue)
    }

    /// Compose's packing: `(fraction * 255 + 0.5).toInt()`, clamped.
    static func channel(_ fraction: Double) -> UInt8 {
        UInt8(clamping: Int((min(max(fraction, 0), 1) * 255 + 0.5).rounded(.down)))
    }
}

private extension String {
    func leftPadded(to width: Int) -> String {
        count >= width ? self : String(repeating: "0", count: width - count) + self
    }
}
