import Foundation
import FerrexFoundation

struct StorySource: Decodable, Equatable {
    let file_id: UUID
    let revision: String
    let enabled: Bool
    // An older or incomplete answer cannot authorize management.
    let can_manage: Bool?
    // Remains stable across a change in enrollment on this exact file.
    var file_revision: String? = nil
    var pause_context: Bool? = nil
    // These two playback controls work without enrolling in Story history.
    var tools: Bool? = nil
}

struct StorySpan: Encodable, Equatable {
    let start_ms: UInt64
    let end_ms: UInt64
}

enum StoryMode: String, Encodable {
    case callback, recap, thread, recent
    case movieSoFar = "movie_so_far"
}

struct StoryMoment: Decodable, Equatable {
    let until_ms: UInt64
    let source_ms: UInt64
    let season: UInt16?
    let episode: UInt16?

    var valid: Bool {
        source_ms <= 604_800_000 && (season == nil) == (episode == nil)
            && (season ?? 0) <= 32_767 && (episode ?? 0) <= 32_767
    }

    var label: String {
        let prefix = if let season, let episode { "S\(season) E\(episode)" } else { "Earlier" }
        return "\(prefix) · \(Self.timestamp(source_ms))"
    }

    static func timestamp(_ milliseconds: UInt64) -> String {
        let seconds = milliseconds / 1_000
        let minutes = String(format: "%02llu:%02llu", seconds / 60 % 60, seconds % 60)
        return seconds < 3_600 ? minutes : "\(seconds / 3_600):\(minutes)"
    }
}

struct StoryReel: Decodable, Equatable {
    let id: UUID
    let bytes: Int64
    let duration_ms: UInt64
    let clips: UInt16
    let next_offset: UInt32?
    let moments: [StoryMoment]?

    var valid: Bool {
        guard id.uuidString != "00000000-0000-0000-0000-000000000000",
              (1...48 * 1024 * 1024).contains(bytes), (1...90_000).contains(duration_ms),
              (1...12).contains(clips), (next_offset ?? 0) <= 16_000 else { return false }
        guard let moments, !moments.isEmpty else { return true }
        guard moments.count == Int(clips), moments.last?.until_ms == duration_ms else { return false }
        var previous: UInt64 = 0
        for marker in moments {
            guard marker.valid, marker.until_ms > previous else { return false }
            previous = marker.until_ms
        }
        return true
    }

    func origin(at elapsedMS: UInt64) -> StoryMoment? {
        moments?.first { elapsedMS < $0.until_ms }
    }

    /// All jumps are relative to the compiled MP4. The time on the film
    /// is descriptive and must never become a seek on either player.
    func sceneStart(from current: StoryMoment?, forward: Bool) -> UInt64? {
        guard valid, let moments, let current, let index = moments.firstIndex(of: current) else { return nil }
        if forward { return index + 1 < moments.count ? current.until_ms : nil }
        return index < 2 ? 0 : moments[index - 2].until_ms
    }
}

/// Keep each report, preview and byte window on the original grant. A sign-in
/// to the same account is still a new grant and cannot complete an old request.
@MainActor
struct StoryConnection {
    let canManage: Bool
    let requireCurrent: @MainActor () throws -> Void
    let send: ClientRequestSend

    init(data: LiveClientData, session: FeatureSession) {
        self.init(canManage: session.fullAccess, requireCurrent: { try data.requireCurrent(session) }, send: data.send)
    }

    init(canManage: Bool, requireCurrent: @escaping @MainActor () throws -> Void, send: @escaping ClientRequestSend) {
        self.canManage = canManage
        self.requireCurrent = requireCurrent
        self.send = send
    }

    private struct Settings: Codable { let enabled: Bool }
    private struct Coverage: Encodable {
        let file_id: UUID
        let revision: String
        let spans: [StorySpan]
    }
    private struct Preview: Encodable, CustomDebugStringConvertible {
        var debugDescription: String { "StoryPreview" }
        let file_id: UUID
        let revision: String
        let position_ms: UInt64
        let mode: StoryMode
        let query: String?
        let offset: UInt32
        let language: String?
        let audio_language: String?
        var include_earlier: Bool? = nil
    }
    struct PreviewResult: Decodable {
        let reel: StoryReel?
        private let reason: String?
        private let suggestions: Threads?

        private enum CodingKeys: String, CodingKey { case reel, reason, suggestions }

        init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            reel = try fields.decodeIfPresent(StoryReel.self, forKey: .reel)
            reason = try fields.decodeIfPresent(String.self, forKey: .reason)
            // Malformed optional hints must never suppress a playable reel.
            suggestions = try? fields.decode(Threads.self, forKey: .suggestions)
        }

        func suggestedPhrases(for mode: StoryMode) -> [String]? {
            guard mode == .callback, reel == nil, reason == "no_match", let suggestions,
                  (1...3).contains(suggestions.phrases.count), suggestions.valid else { return nil }
            return suggestions.phrases
        }

        var emptyNotice: String {
            switch reason ?? "" {
            case "no_coverage": "Watch for a while with Story on, then try again."
            case "no_dialogue": "No timed dialogue was found in the parts you’ve watched. Try Catch me up."
            case "no_recent_line": "Play through the line, then try again within 15 seconds."
            case "audio_unavailable": "Story couldn’t match your audio language in every clip. Choose another audio track to try again."
            default: "No matching scenes in the parts you've played."
            }
        }

        var exchangeNotice: String {
            switch reason {
            case "audio_unavailable": "This exchange isn’t available in your audio language."
            case "no_text_track": "Replay needs a text subtitle track. This video doesn’t have one, but you can still rewind."
            case "dialogue_disabled": "This server doesn’t allow replay to read subtitles. You can still rewind the video."
            case "subtitle_unavailable": "No captions in the selected language. Choose another subtitle language or rewind."
            case "no_dialogue": "No complete line here. Try replay just after someone finishes speaking."
            case "no_recent_line": "No recent line has finished. Try again just after someone speaks."
            default: "No complete exchange found here. You can still rewind the video."
            }
        }
    }
    struct Threads: Decodable, CustomDebugStringConvertible {
        let phrases: [String]
        var debugDescription: String { "Threads(count: \(phrases.count))" }

        var valid: Bool {
            phrases.count <= 6 && Set(phrases).count == phrases.count && phrases.allSatisfy { text in
                (1...96).contains(text.utf8.count) && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    && !text.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
            }
        }
    }

    /// AVPlayer can report a locale with an underscore. Keep the region or
    /// script when it is a short language tag. Never send a track's title.
    nonisolated static func languageCode(_ raw: String?) -> String? {
        guard let raw, (2...32).contains(raw.utf8.count) else { return nil }
        let tag = raw.replacingOccurrences(of: "_", with: "-")
        let parts = tag.split(separator: "-", omittingEmptySubsequences: false)
        guard let language = parts.first, (2...3).contains(language.count),
              language.allSatisfy({ $0.isASCII && $0.isLetter }),
              !["und", "zxx", "mul"].contains(language.lowercased()),
              parts.dropFirst().allSatisfy({ part in
                  (1...8).contains(part.count) && part.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) }
              }) else { return nil }
        return tag
    }

    func sendStoryRequest(_ request: NativeRequest) async throws -> NativeResponse {
        try Task.checkCancellation()
        try requireCurrent()
        let answer = try await send(request)
        try Task.checkCancellation()
        try requireCurrent()
        return try answer.requireSuccess()
    }

    func json<T: Decodable>(_ request: NativeRequest, limit: Int = 16 * 1024) async throws -> T {
        var request = request
        request.maximumResponseBytes = limit
        request.replayAfterRefresh = request.method == .get
        let response = try await sendStoryRequest(request)
        guard response.status == 200, response.body.count <= limit else { throw NativeRequestError.undecodable }
        let answer: NativeEnvelope<T> = try response.decodeJSON()
        guard answer.status == "success" else { throw NativeRequestError.undecodable }
        return answer.data
    }

    func source(_ file: UUID) async throws -> StorySource {
        let source: StorySource = try await json(NativeRequest(
            path: "api/v1/story/source/\(file.uuidString.lowercased())", evidence: .accessRefusal))
        guard source.file_id == file, (1...512).contains(source.revision.utf8.count) else {
            throw NativeRequestError.undecodable
        }
        return source
    }

    func storyEnabled() async throws -> Bool {
        guard canManage else { throw NativeRequestError.notReady }
        let result: Settings = try await json(NativeRequest(path: "api/v1/story/settings"))
        return result.enabled
    }

    func setEnabled(_ enabled: Bool) async throws {
        guard canManage else { throw NativeRequestError.notReady }
        let result: Settings = try await json(.json(.put, path: "api/v1/story/settings", body: Settings(enabled: enabled)))
        guard result.enabled == enabled else { throw NativeRequestError.undecodable }
    }

    func setEnabled(_ enabled: Bool, file: UUID) async throws -> StorySource {
        try await setEnabled(enabled)
        let refreshed = try await source(file)
        guard refreshed.enabled == enabled else { throw NativeRequestError.stale }
        return refreshed
    }

    func report(_ spans: [StorySpan], source: StorySource) async throws {
        guard source.enabled, (1...32).contains(spans.count), spans.allSatisfy({
            $0.end_ms > $0.start_ms && (100...120_000).contains($0.end_ms - $0.start_ms)
        }) else { throw NativeRequestError.invalidPath }
        let report = Coverage(file_id: source.file_id, revision: source.revision, spans: spans)
        let returned: StorySource = try await json(.json(.post, path: "api/v1/story/coverage",
                                                        body: report, evidence: .accessRefusal))
        guard returned.enabled, returned.file_id == source.file_id, returned.revision == source.revision else {
            throw NativeRequestError.stale
        }
    }

    private func permitted(_ source: StorySource, earlier: Bool) -> Bool {
        source.enabled && (!earlier || (canManage && source.can_manage == true && source.pause_context == true))
    }

    func context(_ source: StorySource, at position: UInt64, language: String?, audioLanguage: String?,
                 includeEarlier: Bool) async throws -> StoryContext {
        guard source.pause_context == true, permitted(source, earlier: includeEarlier) else {
            throw NativeRequestError.notReady
        }
        let request = Preview(file_id: source.file_id, revision: source.revision, position_ms: position,
                              mode: .callback, query: nil, offset: 0, language: Self.languageCode(language),
                              audio_language: Self.languageCode(audioLanguage), include_earlier: includeEarlier ? true : nil)
        let result: StoryContext = try await json(.json(.post, path: "api/v1/story/context",
                                                       body: request, evidence: .accessRefusal))
        guard result.valid(at: position, earlier: includeEarlier),
              (!result.can_include_earlier && result.can_recap_movie != true) || permitted(source, earlier: true)
        else { throw NativeRequestError.undecodable }
        return result
    }

    func threads(_ source: StorySource, at position: UInt64, language: String?,
                 audioLanguage: String?, includeEarlier: Bool = false) async throws -> [String] {
        guard permitted(source, earlier: includeEarlier) else { throw NativeRequestError.notReady }
        let request = Preview(file_id: source.file_id, revision: source.revision, position_ms: position,
                              mode: .thread, query: nil, offset: 0, language: Self.languageCode(language),
                              audio_language: Self.languageCode(audioLanguage), include_earlier: includeEarlier ? true : nil)
        let answer: Threads = try await json(.json(.post, path: "api/v1/story/threads",
                                                  body: request, evidence: .accessRefusal))
        guard answer.valid else { throw NativeRequestError.undecodable }
        return answer.phrases
    }

    func preview(_ source: StorySource, at position: UInt64, mode: StoryMode,
                 query: String, offset: UInt32, language: String?, audioLanguage: String?,
                 includeEarlier: Bool = false) async throws -> PreviewResult {
        let text = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard permitted(source, earlier: includeEarlier || mode == .movieSoFar),
              (mode != .recent && mode != .movieSoFar) || (source.pause_context == true && !includeEarlier),
              mode != .movieSoFar || position >= 1_000, offset <= 16_000, text.utf8.count <= 512,
              mode == .thread || offset == 0 else { throw NativeRequestError.invalidPath }
        let request = Preview(file_id: source.file_id, revision: source.revision, position_ms: position,
            mode: mode, query: mode == .thread && !text.isEmpty ? text : nil, offset: offset,
            language: Self.languageCode(language), audio_language: Self.languageCode(audioLanguage),
            include_earlier: includeEarlier ? true : nil)
        let result: PreviewResult = try await json(.json(.post, path: "api/v1/story/preview",
                                                        body: request, evidence: .accessRefusal))
        if let reel = result.reel {
            guard reel.valid, reel.next_offset.map({ mode == .thread && $0 > offset }) ?? true else {
                throw NativeRequestError.undecodable
            }
        }
        return result
    }

    func chunk(_ reel: StoryReel, first: Int64, last: Int64) async throws -> CatalogChunk {
        guard reel.valid, first >= 0, last >= first, last < reel.bytes, last - first < 512 * 1024 else {
            throw NativeRequestError.invalidPath
        }
        let length = Int(last - first + 1)
        let answer = try await sendStoryRequest(NativeRequest(path: "api/v1/story/reels/\(reel.id.uuidString.lowercased())",
            headers: ["Range": "bytes=\(first)-\(last)", "Accept-Encoding": "identity"],
            accept: .mediaType("video/mp4"), evidence: .accessRefusal, maximumResponseBytes: length))
        guard answer.status == 206, answer.header("Content-Type") == "video/mp4",
              answer.header("Content-Range") == "bytes \(first)-\(last)/\(reel.bytes)",
              answer.header("Content-Length") == "\(length)", answer.body.count == length,
              (answer.header("Content-Encoding") ?? "identity").lowercased() == "identity" else {
            throw NativeRequestError.undecodable
        }
        return CatalogChunk(bytes: answer.body, length: reel.bytes, type: "video/mp4")
    }
}
