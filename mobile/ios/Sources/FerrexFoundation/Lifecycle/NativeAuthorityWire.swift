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
    let username: String
    let password: String
    let device_info: DeviceInfo
    let remember_device: Bool
    /// Base64 Ed25519 public key, only when remembering this device.
    let device_public_key: String?
    let device_key_alg: String?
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
    /// One result row; a row whose `id` is not a `{"Kind": "uuid"}` object is skipped.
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

/// POST api/v1/media/references:resolve and its authority-scoped envelope.
struct ReferenceResolveWire: Decodable {
    struct Scope: Codable, Equatable {
        let account_id: String
        let server_id: String
        let policy_revision: Int64
        let corpus_revision: Int64
    }
    struct Request: Encodable {
        let schema_version: Int
        let request_id: String
        let media_ids: [[String: String]]
        let expected: Scope
    }
    /// One hydrated reference. Fields that do not have the movie shape read as
    /// nil, and the caller drops the entry.
    struct Entry: Decodable {
        struct Movie: Decodable {
            struct File: Decodable {
                let id: String
                /// The library file name; its extension names the container.
                let filename: String?
            }
            let id: String
            let library_id: String
            let title: String
            let file: File
        }
        let mediaID: [String: String]?
        let libraryID: String?
        let movie: Movie?
        enum CodingKeys: String, CodingKey { case media_id, library_id, reference }
        init(from decoder: any Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            mediaID = try? values.decode([String: String].self, forKey: .media_id)
            libraryID = try? values.decode(String.self, forKey: .library_id)
            movie = (try? values.decode([String: Movie].self, forKey: .reference))?["Movie"]
        }
    }
    let schema_version: Int
    let request_id: String
    let authority: Scope
    let items: [Entry]
}
