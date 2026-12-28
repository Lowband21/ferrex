import Foundation

// Typed wire shapes for the owner's own lifecycle and engineering requests.
// Field names follow the server's JSON exactly.

/// Device-bound sign-in, as Android's `DevicePasswordLoginRequest` and the
/// desktop player send it.
enum NativeDeviceLogin {
    static let path = "api/v1/auth/device/login"
    /// The server's `Platform` value for this client.
    static let platform = "ios"
    static let keyAlgorithm = "ed25519"
    /// Sent on every owner request. The server folds the User-Agent into this
    /// device's fingerprint, so it must never change: another value would
    /// register the phone as a new device record and lose what was attached to
    /// the old one (its possession key and enrolment).
    static let userAgent = "FerrexIOS/1"
}

/// A short-lived sign-in proof. Never save it with a server selection.
public enum NativeSignInCode: Sendable, SensitiveSessionValue {
    case authenticator(String)
    case provider(String)
    public var playerCode: String? {
        if case .provider(let code) = self { return code }
        return nil
    }
    var localCode: String? {
        if case .authenticator(let code) = self { return code }
        return nil
    }
}

/// Only offer a browser link on the server's canonical player route.
struct NativeSignInMethods: Decodable {
    let oidc_player_url: String?

    var playerURL: URL? {
        guard let address = oidc_player_url,
              let url = URL(string: address), let host = url.host, url.user == nil, url.password == nil,
              url.query == nil, url.fragment == nil, url.path == "/api/v1/auth/oidc/player",
              url.scheme == "https" || (url.scheme == "http" && ["localhost", "127.0.0.1", "[::1]"].contains(host))
        else { return nil }
        return url
    }
}

/// POST api/v1/auth/device/login. `remember_device` is always sent: when it
/// is omitted the server's remember-by-default policy decides, and a
/// remembered device without a key is refused.
struct DeviceLoginWire: Encodable {
    struct DeviceInfo: Encodable {
        /// `DeviceSigningIdentity.deviceID()`, lowercased: the remote channel's device key.
        let device_id: String
        let device_name: String
        let platform: String
        let app_version: String
    }
    let username: String?
    let password: String?
    let device_info: DeviceInfo
    let remember_device: Bool
    /// Base64 Ed25519 public key, only when remembering this device.
    let device_public_key: String?
    let device_key_alg: String?
    var two_factor_code: String?
    var oidc_code: String?
    var expected_user_id: String?
}

struct RefreshWire: Encodable {
    let refresh_token: String
}

struct CurrentUserWire: Decodable {
    let id: String
    let username: String?
}

/// POST api/v1/media/query for the engineering movie browse.
struct MediaQueryWire: Encodable {
    struct Filters: Encodable {
        let media_type: String
        let genres: [String]
        let library_ids: [String]
    }
    struct Sort: Encodable {
        let primary: String
        let order: String
    }
    struct Pagination: Encodable {
        let offset: Int
        let limit: Int
    }
    /// An invalid row ID rejects the batch before reference resolution.
    struct Row: Decodable {
        let id: [String: String]?
        enum CodingKeys: String, CodingKey { case id }
        init(from decoder: any Decoder) throws {
            id = try? decoder.container(keyedBy: CodingKeys.self).decode([String: String].self, forKey: .id)
        }
    }
    let filters: Filters
    let sort: Sort
    let pagination: Pagination
}
