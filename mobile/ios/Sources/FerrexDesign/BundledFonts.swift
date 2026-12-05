import CoreText
import Foundation

/// Fonts shipped in FerrexDesign's resource bundle.
///
/// Add font files anywhere under `Sources/FerrexDesign/Resources/` and list
/// their file names in `Resources/FontManifest.json`. SwiftPM copies them flat
/// into the bundle, so names must be unique. A listed font that is missing or
/// does not register is an error, never a silent fallback to the system font.
public enum FerrexBundledFonts {
    public enum Failure: Error, Equatable {
        case manifestMissing
        case manifestInvalid
        case fontMissing(String)
        case registrationFailed(String)
    }

    /// FerrexDesign's resource bundle.
    public static var bundle: Bundle { .module }

    /// The font file names `FontManifest.json` lists, in registration order.
    public static func manifest() throws -> [String] {
        struct Manifest: Decodable { let fonts: [String] }
        guard let url = bundle.url(forResource: "FontManifest", withExtension: "json") else {
            throw Failure.manifestMissing
        }
        do {
            return try JSONDecoder().decode(Manifest.self, from: Data(contentsOf: url)).fonts
        } catch {
            throw Failure.manifestInvalid
        }
    }

    /// Registers every listed font for this process and returns their files.
    /// A font this process already registered counts as registered.
    @discardableResult
    public static func register() throws -> [URL] {
        try manifest().map { (name: String) throws -> URL in
            let file = name as NSString
            guard let url = bundle.url(forResource: file.deletingPathExtension, withExtension: file.pathExtension) else {
                throw Failure.fontMissing(name)
            }
            var error: Unmanaged<CFError>?
            if !CTFontManagerRegisterFontsForURL(url as CFURL, .process, &error) {
                let code = error.map { CFErrorGetCode($0.takeRetainedValue()) }
                if code != CTFontManagerError.alreadyRegistered.rawValue {
                    throw Failure.registrationFailed(name)
                }
            }
            return url
        }
    }
}
