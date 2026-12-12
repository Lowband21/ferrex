#if os(iOS)
import Foundation

/// The logical movie/episode, never the UUID of the streaming file.
public struct NativeWatchMedia: Codable, Hashable, Sendable {
    public let logical: UUID
    public let kind: NativePlaybackKind

    public init(logical: UUID, kind: NativePlaybackKind) {
        self.logical = logical
        self.kind = kind
    }

    public init(from decoder: any Decoder) throws {
        let fields = try [String: String](from: decoder)
        guard fields.count == 1, let field = fields.first, let kind = NativePlaybackKind(rawValue: field.key),
              let id = UUID(uuidString: field.value), id.isJournalID, id.journalID == field.value else {
            throw JournalError.invalidOperation
        }
        self.init(logical: id, kind: kind)
    }

    public func encode(to encoder: any Encoder) throws {
        guard logical.isJournalID else { throw JournalError.invalidOperation }
        try [kind.rawValue: logical.journalID].encode(to: encoder)
    }

    var stream: String { "watch/" + logical.journalID }
}

struct WatchKey: Codable, Hashable, Sendable {
    let kind: String
    let provider: String
    let movie_id: Int64?
    let series_id: Int64?
    let season_number: UInt16?
    let episode_number: UInt16?

    func matches(_ media: NativeWatchMedia) -> Bool {
        guard provider == "tmdb" else { return false }
        switch media.kind {
        case .movie:
            return kind == "movie" && (movie_id ?? 0) > 0 && series_id == nil &&
                season_number == nil && episode_number == nil
        case .episode:
            return kind == "episode" && movie_id == nil && (series_id ?? 0) > 0 &&
                season_number != nil && episode_number != nil
        }
    }
}

enum WatchWire {
    static func request(_ method: NativeRequest.Method, _ path: String, body: Data? = nil) -> NativeRequest {
        NativeRequest(method, path: "api/v1/" + path, body: body.map(NativeRequest.Body.json),
                      evidence: [.reachability, .accessRefusal], maximumResponseBytes: 128 * 1024)
    }

    private struct Refusal: Decodable {
        struct Detail: Decodable {
            let code: String
            let delivery: String
            let status: Int
        }
        let error: Detail
    }

    /// The server may have committed even when there was an error producing
    /// the reply. Only a definite refusal may retire an identified operation.
    static func failure(_ response: NativeResponse) -> JournalDecision {
        guard (400...499).contains(response.status),
              ![401, 403, 408, 425, 429].contains(response.status),
              let detail = try? response.decodeJSON(Refusal.self).error,
              detail.status == response.status, detail.delivery == "rejected",
              detail.code != "watch_state_initialization_required" else { return .retry }
        return response.status == 409 ? .conflict : .rejected(response.status)
    }
}
#endif
