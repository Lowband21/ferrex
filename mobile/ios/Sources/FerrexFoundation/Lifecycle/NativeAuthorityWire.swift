import Foundation

// Typed wire shapes for the owner's own lifecycle and engineering requests.
// Field names follow the server's JSON exactly.

struct LoginWire: Encodable {
    let username: String
    let password: String
    let device_name: String
}

struct RefreshWire: Encodable {
    let refresh_token: String
}

struct CurrentUserWire: Decodable {
    let id: String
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
            struct File: Decodable { let id: String }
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
