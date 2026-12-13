import Foundation

/// Hand-entered codes may be grouped. QR values must already be canonical.
public struct NativeTVCode: Equatable, Sendable, CustomStringConvertible {
    public let value: String
    public var description: String { "NativeTVCode(redacted)" }

    public init?(_ input: String) {
        guard input.utf8.count <= 64, input.utf8.allSatisfy({ $0 < 128 }) else { return nil }
        let code = input.uppercased().filter { $0 != " " && $0 != "-" }
        guard code.utf8.count == 8, code.utf8.allSatisfy({ "0123456789ABCDEFGHJKMNPQRSTVWXYZ".utf8.contains($0) })
        else { return nil }
        self.value = code
    }
}

public struct NativeTVLink: Equatable, Sendable, CustomStringConvertible {
    public let serverID: UUID
    public let code: NativeTVCode
    public var description: String { "NativeTVLink(redacted)" }

    public init?(_ input: String) {
        guard let fields = nativeLinkQuery(input, prefix: "ferrex://tv-authorize?", keys: ["version", "server_id", "code"]),
              fields["version"] == "1", let server = fields["server_id"], let id = UUID(deviceWire: server),
              let raw = fields["code"], let code = NativeTVCode(raw), raw == code.value else { return nil }
        self.serverID = id
        self.code = code
    }
}

/// A closed ASCII grammar. External links cannot provide another endpoint,
/// personal account, redirect, path, fragment or percent-encoded duplicate.
func nativeLinkQuery(_ input: String, prefix: String, keys: Set<String>, optional: Set<String> = []) -> [String: String]? {
    guard input.utf8.count <= 256, input.hasPrefix(prefix), input.utf8.allSatisfy({ (33...126).contains($0) }),
          !input.contains("%"), !input.contains("#") else { return nil }
    var result: [String: String] = [:]
    for field in input.dropFirst(prefix.count).split(separator: "&", omittingEmptySubsequences: false) {
        let pair = field.split(separator: "=", omittingEmptySubsequences: false)
        guard pair.count == 2, !pair[1].isEmpty else { return nil }
        let key = String(pair[0])
        guard keys.contains(key) || optional.contains(key), result[key] == nil else { return nil }
        result[key] = String(pair[1])
    }
    return keys.isSubset(of: result.keys) ? result : nil
}
