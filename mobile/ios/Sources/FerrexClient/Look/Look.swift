import Foundation
import FerrexDesign

/// The colors of an account by token name, and the name of the picture behind its pages. The
/// server answers in this form, and the phone keeps it in the same one.
struct Look: Equatable, Sendable {
    var colors: [String: FerrexARGB] = [:]
    /// The same name is always the same picture.
    var picture: String?
}

extension Look: Codable {
    private enum Part: CodingKey { case colors, picture }

    /// A single color that cannot be read counts as missing. A newer server may have some.
    private struct Tone: Decodable {
        let color: FerrexARGB?

        init(from decoder: any Decoder) throws {
            color = (try? decoder.singleValueContainer().decode(String.self)).flatMap(Look.color)
        }
    }

    init(from decoder: any Decoder) throws {
        let parts = try decoder.container(keyedBy: Part.self)
        colors = try parts.decode([String: Tone].self, forKey: .colors).compactMapValues(\.color)
        let name = try? parts.decode(String.self, forKey: .picture)
        picture = name.flatMap { $0.isHexadecimal(digits: 32) ? $0 : nil }
    }

    func encode(to encoder: any Encoder) throws {
        var parts = encoder.container(keyedBy: Part.self)
        try parts.encode(colors.mapValues(Self.text), forKey: .colors)
        try parts.encodeIfPresent(picture, forKey: .picture)
    }

    /// Reads `#RRGGBBAA`. The tokens have the alpha in front.
    static func color(_ text: String) -> FerrexARGB? {
        guard text.count == 9, text.first == "#", text.dropFirst().allSatisfy(\.isHexDigit),
              let value = UInt32(text.dropFirst(), radix: 16) else { return nil }
        return FerrexARGB(value >> 8 | value << 24)
    }

    static func text(_ color: FerrexARGB) -> String {
        String(format: "#%08X", color.value << 8 | color.value >> 24)
    }
}

extension String {
    /// Whether this is a name of so many lower-case digits, which is safe as a part of a path.
    func isHexadecimal(digits: Int) -> Bool {
        utf8.count == digits && utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
}
