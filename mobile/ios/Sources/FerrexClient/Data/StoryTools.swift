import FerrexFoundation
import Foundation

/// Bind a remembered position or a selected entrance to one edition.
struct StoryPlace: Codable, Equatable, Sendable {
    let file_id: UUID
    let file_revision: String
    let position_ms: UInt64

    var valid: Bool {
        (1...512).contains(file_revision.utf8.count) && position_ms < 604_800_000
    }
}

struct StoryPlaces: Decodable, Equatable, Sendable {
    struct Mark: Decodable, Equatable, Sendable {
        enum Kind: String, Decodable, Sendable { case chapter, dialogue, interval }
        let start_ms: UInt64
        let still_ms: UInt64
        let kind: Kind
    }

    let file_id: UUID
    let file_revision: String
    let duration_ms: UInt64
    let marks: [Mark]

    func valid(for file: UUID, limit: UInt64?) -> Bool {
        guard file_id == file, (1...512).contains(file_revision.utf8.count),
              (1...604_800_000).contains(duration_ms), (1...480).contains(marks.count),
              marks.first?.start_ms == 0 else { return false }
        var end = min(limit ?? duration_ms, duration_ms)
        for mark in marks.reversed() {
            guard mark.start_ms <= mark.still_ms, mark.still_ms < end else { return false }
            end = mark.start_ms
        }
        return true
    }

    func point(_ ms: UInt64) -> StoryPlace {
        StoryPlace(file_id: file_id, file_revision: file_revision, position_ms: ms)
    }
}

extension StoryConnection {
    /// A replaced file or revoked route needs a fresh title and source.
    /// Retrying the same preview with its old revision cannot repair it.
    static func needsFreshTitle(_ error: Error) -> Bool {
        guard let error = error as? NativeRequestError else { return false }
        switch error {
        case .stale: return true
        case .http(let status): return [401, 403, 404, 409, 410, 412].contains(status)
        default: return false
        }
    }

    private struct Exchange: Encodable {
        let file_id: UUID
        let revision: String
        let from_ms: UInt64
        let position_ms: UInt64
        let language: String?
        let audio_language: String?
    }

    func replayExchange(_ source: StorySource, from start: UInt64, to end: UInt64,
                        captions: String?, audio: String?) async throws -> PreviewResult {
        guard source.tools == true, start < end, end <= 604_800_000, end - start <= 30_000 else {
            throw NativeRequestError.invalidPath
        }
        let query = Exchange(file_id: source.file_id, revision: source.revision, from_ms: start, position_ms: end,
                             language: Self.languageCode(captions), audio_language: Self.languageCode(audio))
        let result: PreviewResult = try await json(.json(.post, path: "api/v1/story/exchange", body: query,
                                                         evidence: .accessRefusal))
        if let reel = result.reel {
            guard reel.valid, reel.clips == 1, reel.next_offset == nil,
                  let moment = reel.moments?.first, (start..<end).contains(moment.source_ms),
                  reel.duration_ms <= end - moment.source_ms else { throw NativeRequestError.undecodable }
        }
        return result
    }

    private struct PlacesRequest: Encodable {
        let file_id: UUID
        let limit_ms: UInt64?
        let language: String?
    }

    func places(_ file: UUID, through limit: UInt64?) async throws -> StoryPlaces {
        guard limit != 0 else { throw NativeRequestError.invalidPath }
        let query = PlacesRequest(file_id: file, limit_ms: limit, language: Self.languageCode(
            Locale.current.language.languageCode?.identifier))
        let result: StoryPlaces = try await json(.json(.post, path: "api/v1/story/places", body: query,
                                                       evidence: .accessRefusal), limit: 64 * 1024)
        guard result.valid(for: file, limit: limit) else { throw NativeRequestError.undecodable }
        return result
    }

    func still(_ point: StoryPlace) async throws -> Data {
        guard point.valid else { throw NativeRequestError.invalidPath }
        let limit = 512 * 1024
        var request = try NativeRequest.json(.post, path: "api/v1/story/still", body: point,
                                             accept: .mediaType("image/jpeg"), evidence: .accessRefusal)
        request.maximumResponseBytes = limit
        request.replayAfterRefresh = false
        request.headers["Accept-Encoding"] = "identity"
        let answer = try await sendStoryRequest(request)
        guard answer.status == 200, answer.header("Content-Type")?.lowercased() == "image/jpeg",
              (1...limit).contains(answer.body.count),
              (answer.header("Content-Encoding") ?? "identity").lowercased() == "identity",
              answer.body.starts(with: [0xff, 0xd8]) else { throw NativeRequestError.undecodable }
        return answer.body
    }

    func recover(_ point: StoryPlace) async throws {
        guard point.valid else { throw NativeRequestError.invalidPath }
        let confirmed: StoryPlace = try await json(.json(.post, path: "api/v1/story/recover", body: point,
                                                        evidence: .accessRefusal))
        guard confirmed == point else { throw NativeRequestError.stale }
    }

    private struct Anchor: Decodable { let anchor: StoryPlace? }

    func anchor(_ source: StorySource) async throws -> StoryPlace? {
        guard source.tools == true, source.enabled else { return nil }
        let path = "api/v1/story/anchor/" + source.file_id.uuidString.lowercased()
        let response: Anchor = try await json(NativeRequest(path: path, evidence: .accessRefusal))
        return response.anchor.flatMap { $0.valid ? $0 : nil }
    }

    private struct AnchorRequest: Encodable {
        let file_id: UUID
        let revision: String
        let position_ms: UInt64
    }

    func markAnchor(_ source: StorySource, at position: UInt64) async throws {
        guard source.enabled, source.tools == true, position < 604_800_000 else { throw NativeRequestError.invalidPath }
        let point = AnchorRequest(file_id: source.file_id, revision: source.revision, position_ms: position)
        let _: Anchor = try await json(.json(.post, path: "api/v1/story/anchor", body: point, evidence: .accessRefusal))
    }
}
