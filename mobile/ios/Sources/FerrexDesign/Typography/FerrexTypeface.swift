import CoreText
import Foundation
import SwiftUI
import UIKit

/// Whether the client's typeface is in use.
public enum FerrexTypefaceAvailability: Equatable, Sendable {
    /// The bundled Inter variable font registered; text renders in it.
    case bundled(family: String, postScriptName: String)
    /// The font did not load. Text falls back to the system font at the same
    /// sizes and weights; the client's own tests fail on this state.
    case unavailable(FerrexBundledFonts.Failure)
}

/// The app typeface: Inter, the variable font the Android app ships
/// (`res/font/inter_variable.ttf`, byte-identical to `design/assets/fonts/Inter.ttf`,
/// SHA-256 29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031).
///
/// Like Android (`ModernBrowseTheme.inter`), weights set the font's `wght` axis
/// directly instead of relying on weight synthesis or named instances, so
/// in-between weights such as 550 render as drawn. Android sets no other axis,
/// so the optical-size axis stays at the font's default (14); it is pinned
/// here too, so glyphs match Android at every size.
///
/// The font registers lazily, once per process, on first use.
public enum FerrexTypeface {
    /// The family name the bundled font reports.
    public static let familyName = "Inter"
    /// Inter's default optical size, which Android leaves in place.
    public static let opticalSize: Double = 14
    /// The font file, as `FontManifest.json` lists it.
    static let fontFileName = "Inter.ttf"
    /// The font's licence (SIL Open Font License 1.1), shipped beside it.
    static let licenceFileName = "Inter-OFL.txt"

    /// Registers the font on first call; later calls return the same result.
    public static var availability: FerrexTypefaceAvailability { registration }

    /// The licence text that must accompany the bundled font, for the
    /// Settings slice's notices screen.
    public static func licence() throws -> FerrexFontLicence {
        guard let url = FerrexBundledFonts.bundle.url(forResource: "Inter-OFL", withExtension: "txt") else {
            throw FerrexBundledFonts.Failure.fontMissing(licenceFileName)
        }
        return FerrexFontLicence(family: familyName, name: "SIL Open Font License 1.1",
                                 text: try String(contentsOf: url, encoding: .utf8))
    }

    /// A SwiftUI font at a fixed point size and numeric weight (100...900).
    /// Prefer `.ferrexFont(_:)`, which adds Dynamic Type, Bold Text and line height.
    public static func font(size: CGFloat, weight: Double) -> Font {
        if let font = ctFont(size: size, weight: weight) {
            return Font(font)
        }
        return Font.system(size: size, weight: systemWeight(weight))
    }

    /// The font's natural line height (ascent + descent + leading) at a size.
    public static func naturalLineHeight(size: CGFloat, weight: Double) -> CGFloat {
        if let font = ctFont(size: size, weight: weight) {
            return CTFontGetAscent(font) + CTFontGetDescent(font) + CTFontGetLeading(font)
        }
        return UIFont.systemFont(ofSize: size, weight: systemUIWeight(weight)).lineHeight
    }

    /// The Core Text font with `wght` and `opsz` set, or nil when unavailable.
    static func ctFont(size: CGFloat, weight: Double) -> CTFont? {
        guard case .bundled(_, let postScriptName) = registration else { return nil }
        let axes: [NSNumber: NSNumber] = [
            NSNumber(value: weightAxis): NSNumber(value: clampedWeight(weight)),
            NSNumber(value: opticalSizeAxis): NSNumber(value: opticalSize),
        ]
        let attributes: [String: Any] = [
            kCTFontNameAttribute as String: postScriptName,
            kCTFontVariationAttribute as String: axes,
        ]
        let descriptor = CTFontDescriptorCreateWithAttributes(attributes as CFDictionary)
        return CTFontCreateWithFontDescriptor(descriptor, size, nil)
    }

    /// An OpenType axis identifier from its four-character tag ("wght" -> 0x77676874).
    static func axisIdentifier(_ tag: String) -> UInt32 {
        tag.utf8.reduce(UInt32(0)) { $0 << 8 | UInt32($1) }
    }

    static let weightAxis = axisIdentifier("wght")
    static let opticalSizeAxis = axisIdentifier("opsz")

    /// Inter's weight axis runs 100...900.
    static func clampedWeight(_ weight: Double) -> Double {
        min(max(weight, 100), 900)
    }

    private static let registration: FerrexTypefaceAvailability = register()

    private static func register() -> FerrexTypefaceAvailability {
        let urls: [URL]
        do {
            urls = try FerrexBundledFonts.register()
        } catch let failure as FerrexBundledFonts.Failure {
            return .unavailable(failure)
        } catch {
            return .unavailable(.registrationFailed(fontFileName))
        }
        guard let url = urls.first(where: { $0.lastPathComponent == fontFileName }) else {
            return .unavailable(.fontMissing(fontFileName))
        }
        guard let descriptors = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor],
              let descriptor = descriptors.first,
              let postScriptName = CTFontDescriptorCopyAttribute(descriptor, kCTFontNameAttribute) as? String,
              let family = CTFontDescriptorCopyAttribute(descriptor, kCTFontFamilyNameAttribute) as? String
        else {
            return .unavailable(.registrationFailed(fontFileName))
        }
        return .bundled(family: family, postScriptName: postScriptName)
    }

    /// The nearest system weight, for the fallback only.
    static func systemWeight(_ weight: Double) -> Font.Weight {
        switch clampedWeight(weight) {
        case ..<150: .ultraLight
        case ..<250: .thin
        case ..<350: .light
        case ..<450: .regular
        case ..<550: .medium
        case ..<650: .semibold
        case ..<750: .bold
        case ..<850: .heavy
        default: .black
        }
    }

    private static func systemUIWeight(_ weight: Double) -> UIFont.Weight {
        switch clampedWeight(weight) {
        case ..<150: .ultraLight
        case ..<250: .thin
        case ..<350: .light
        case ..<450: .regular
        case ..<550: .medium
        case ..<650: .semibold
        case ..<750: .bold
        case ..<850: .heavy
        default: .black
        }
    }
}

/// A bundled font's licence, for display in the app's notices.
public struct FerrexFontLicence: Equatable, Sendable {
    public let family: String
    public let name: String
    public let text: String
}
