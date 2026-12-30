import Foundation
import FerrexConnectFfi

enum ItemVisibility: String, Codable, CaseIterable, Sendable {
    case owner = "private", shared, everyone = "public"

    var name: String { rawValue.capitalized }
    var explanation: String {
        switch self {
        case .owner: "Only you"
        case .shared: "You and the people you select"
        case .everyone: "Everyone on this server, including people who join later"
        }
    }
}

enum SharingTarget: Equatable, Sendable {
    case collection(String), channel(String), playlist(String, String, Int64)

    func path() throws -> String {
        let (kind, id): (String, String)
        switch self {
        case .collection(let item): (kind, id) = ("collections", item)
        case .channel(let item): (kind, id) = ("channels", item)
        case .playlist(let library, let item, _):
            guard let shelf = UUID(uuidString: library), shelf.uuidString.lowercased() == library.lowercased() else {
                throw FeatureRequestError.Invalid
            }
            (kind, id) = ("music/\(shelf.uuidString.lowercased())/playlists", item)
        }
        guard let uuid = UUID(uuidString: id), uuid.uuidString.lowercased() == id.lowercased() else {
            throw FeatureRequestError.Invalid
        }
        return "/api/v1/\(kind)/\(uuid.uuidString.lowercased())/visibility"
    }
}

enum ChannelProgressMode: String, Codable, CaseIterable, Sendable {
    case shared, individual

    var explanation: String {
        switch self {
        case .shared: "One saved place. Play joins anyone already watching. Everyone can control playback."
        case .individual: "Play joins the first viewer, who controls playback. Guests keep their own place and can play separately."
        }
    }
}

struct SharingAccess: Decodable, Sendable {
    struct Bookmark: Decodable, Sendable {
        let title: String
        let position: UInt64
        enum CodingKeys: String, CodingKey { case title, position = "position_ms" }
    }
    let visibility: ItemVisibility
    let isOwner: Bool
    var progress: ChannelProgressMode? = nil
    var bookmark: Bookmark? = nil
    enum CodingKeys: String, CodingKey {
        case visibility, isOwner = "is_owner", progress = "channel_progress", bookmark = "shared_bookmark"
    }

    /// Supplement the verified channel cards from the same response. Earlier
    /// servers only had owned channels and omitted this field.
    static func channels(_ data: Data) throws -> [String: SharingAccess] {
        struct Definition: Decodable {
            let id: String
            let access: SharingAccess?
        }
        struct Row: Decodable {
            let definition: Definition?
            let id: String?
            let access: SharingAccess?
        }
        let rows = try JSONDecoder().decode(SharingEnvelope<[Row]>.self, from: data).data
        var result = [String: SharingAccess]()
        for row in rows {
            if let id = row.definition?.id ?? row.id, let access = row.definition?.access ?? row.access {
                result[id.lowercased()] = access
            }
        }
        return result
    }
}

struct SharingSettings: Decodable, Sendable {
    let visibility: ItemVisibility
    let revision: UInt64
    let isOwner: Bool
    let canChoose: Bool
    let selected: [UUID]?
    var progress: ChannelProgressMode? = nil
    var recordListens: Bool? = nil
    var musicAssistant: Bool? = nil
    enum CodingKeys: String, CodingKey {
        case visibility, revision, isOwner = "is_owner"
        case progress = "channel_progress", recordListens = "record_listens", musicAssistant = "music_assistant"
        case canChoose = "can_share_with_users", selected = "shared_user_ids"
    }
}

struct SharingPerson: Decodable, Identifiable, Sendable {
    let id: UUID
    let displayName: String
    let username: String
    enum CodingKeys: String, CodingKey {
        case id, displayName = "display_name", username
    }
}

struct SharingChange: Encodable, Sendable {
    let visibility: ItemVisibility
    let expectedRevision: UInt64
    let selected: [UUID]
    var progress: ChannelProgressMode? = nil
    var recordListens: Bool? = nil
    var musicAssistant: Bool? = nil
    enum CodingKeys: String, CodingKey {
        case visibility, expectedRevision = "expected_revision", selected = "shared_user_ids"
        case progress = "channel_progress", recordListens = "record_listens", musicAssistant = "music_assistant"
    }
}

struct SharingDraft {
    let saved: SharingSettings
    var visibility: ItemVisibility {
        didSet {
            if visibility != .everyone, musicAssistant != nil { musicAssistant = false }
        }
    }
    var selected: Set<UUID>
    var people: [SharingPerson]?
    var progress: ChannelProgressMode?
    var recordListens: Bool?
    var musicAssistant: Bool?

    init(_ settings: SharingSettings) {
        saved = settings
        visibility = settings.visibility
        selected = Set(settings.selected ?? [])
        progress = settings.progress
        recordListens = settings.recordListens
        musicAssistant = settings.musicAssistant
    }

    var needsPeople: Bool { saved.isOwner && saved.canChoose && visibility == .shared }

    var change: SharingChange? {
        guard saved.isOwner else { return nil }
        var ids = [UUID]()
        if visibility == .shared {
            guard saved.canChoose, let people, !selected.isEmpty,
                  selected.isSubset(of: Set(people.map(\.id))) else { return nil }
            ids = selected.sorted { $0.uuidString < $1.uuidString }
        }
        let mode = visibility == .owner || saved.progress == nil ? nil : progress
        guard visibility != saved.visibility || Set(ids) != Set(saved.selected ?? []) ||
                (mode != nil && mode != saved.progress) || recordListens != saved.recordListens ||
                musicAssistant != saved.musicAssistant else { return nil }
        return SharingChange(visibility: visibility, expectedRevision: saved.revision, selected: ids, progress: mode, recordListens: recordListens,
            musicAssistant: visibility == .everyone ? musicAssistant : nil)
    }
}

private struct SharingEnvelope<T: Decodable>: Decodable {
    let data: T
    enum CodingKeys: String, CodingKey { case status, data }

    init(from decoder: Decoder) throws {
        let body = try decoder.container(keyedBy: CodingKeys.self)
        guard try body.decode(String.self, forKey: .status) == "success" else { throw SharingError.unavailable }
        data = try body.decode(T.self, forKey: .data)
    }
}
enum SharingError: Error {
    case forbidden, conflict, unavailable
    var message: String {
        switch self {
        case .forbidden: "Permission changed. Reload to see your options."
        case .conflict: "Someone changed this item. Reload before choosing visibility again."
        case .unavailable: "Couldn’t confirm visibility. Reload to see the saved settings."
        }
    }
}

extension LiveFeatureData {
    private func sharing<T: Decodable & Sendable>(_ path: String, in session: FeatureSession,
                                                  change: SharingChange? = nil) async throws -> T {
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        let data = try current(session)
        let request = FeatureRequest(method: change == nil ? .get : .put, readOnly: change == nil,
                                     path: path, query: [], body: try change.map { try JSONEncoder().encode($0) },
                                     maximumBytes: 1_048_576)
        // This permission is independent of the media library policy.
        return try await data.feature(request, in: session, content: false) { answer in
            switch answer.status {
            case 200: return try JSONDecoder().decode(SharingEnvelope<T>.self, from: answer.body).data
            case 403: throw SharingError.forbidden
            case 409: throw SharingError.conflict
            default: throw SharingError.unavailable
            }
        }
    }

    func visibility(_ item: SharingTarget, in session: FeatureSession,
                    change: SharingChange? = nil) async throws -> SharingSettings {
        try await sharing(item.path(), in: session, change: change)
    }

    func sharingPeople(in session: FeatureSession) async throws -> [SharingPerson] {
        try await sharing("/api/v1/sharing/users", in: session)
    }
}
