import Foundation
import FerrexFoundation

struct StorySavedEdit: Decodable, Equatable, Identifiable {
    let id: UUID
    let name: String
    let duration_ms: UInt64
    let links: UInt16
    let position_ms: UInt64
    let revision: UInt64

    var valid: Bool {
        id.uuidString != "00000000-0000-0000-0000-000000000000"
            && (1...120).contains(name.utf8.count) && !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !name.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
            && (duration_ms != 0 || links > 0) && links <= 128 && duration_ms <= 43_200_000
            && position_ms <= duration_ms && revision < UInt64(Int64.max)
    }

    var resumable: Bool { position_ms > 0 && position_ms < duration_ms }
}

struct StoryWindow: Decodable, Equatable {
    let start_ms: UInt64
    let total_ms: UInt64
    let next_ms: UInt64?
    let reel: StoryReel

    var endMS: UInt64 { next_ms ?? total_ms }

    func valid(for edit: StorySavedEdit, at requested: UInt64) -> Bool {
        // A cut within the final half-second of a scene may include preroll.
        reel.valid && reel.next_offset == nil && reel.moments?.isEmpty != false && edit.valid && edit.duration_ms == total_ms
            && start_ms <= requested && requested - start_ms < 500 && requested < endMS
            && (next_ms == nil || endMS < total_ms) && endMS - start_ms == reel.duration_ms
    }
}

extension StoryConnection {
    private struct Library: Decodable { let edits: [StorySavedEdit] }
    private struct Play: Encodable {
        let start_ms: UInt64
        let include_unseen: Bool
        let expected_revision: UInt64
        let audio_language: String?
        let language: String?
    }
    private struct Checkpoint: Encodable {
        let expected_revision: UInt64
        let reel_id: UUID
        let position_ms: UInt64
    }

    private func path(_ edit: StorySavedEdit) -> String {
        "api/v1/story/edits/\(edit.id.uuidString.lowercased())"
    }

    func savedEdits(_ source: StorySource, allFiles: Bool = false) async throws -> [StorySavedEdit] {
        guard canManage, source.enabled, source.can_manage == true else { throw NativeRequestError.notReady }
        let library: Library = try await json(NativeRequest(path: "api/v1/story/edits",
            query: allFiles ? [] : [.init("file_id", source.file_id.uuidString.lowercased())],
            evidence: .accessRefusal), limit: 64 * 1024)
        guard library.edits.count <= 32, library.edits.allSatisfy(\.valid),
              Set(library.edits.map(\.id)).count == library.edits.count else { throw NativeRequestError.undecodable }
        return library.edits
    }

    func scenes(_ edit: StorySavedEdit) async throws -> StoryLocalCut {
        guard canManage, edit.valid, edit.duration_ms > 0 else { throw NativeRequestError.notReady }
        return try await json(NativeRequest(path: "\(path(edit))/scenes", evidence: .accessRefusal),
                              limit: StoryManifest.maxBytes + 16 * 1024)
    }

    func replayScenes(_ id: UUID) async throws -> StoryLocalCut {
        guard canManage else { throw NativeRequestError.notReady }
        let path = "api/v1/story/edits/from-replay/\(id.uuidString.lowercased())"
        return try await json(NativeRequest(path: path, evidence: .accessRefusal),
                              limit: StoryManifest.maxBytes + 16 * 1024)
    }

    func removeEdit(_ edit: StorySavedEdit) async throws {
        guard canManage, edit.valid else { throw NativeRequestError.notReady }
        let id: UUID = try await json(NativeRequest(.delete, path: path(edit), evidence: .accessRefusal))
        guard id == edit.id else { throw NativeRequestError.undecodable }
    }

    func explicitWindow(_ edit: StorySavedEdit, revision: UInt64, at position: UInt64,
                        audioLanguage: String?, language: String?) async throws -> StoryWindow {
        guard canManage, edit.valid, position < edit.duration_ms else { throw NativeRequestError.notReady }
        let play = Play(start_ms: position, include_unseen: true, expected_revision: revision,
                        audio_language: Self.languageCode(audioLanguage), language: Self.languageCode(language))
        let page: StoryWindow = try await json(.json(.post, path: "\(path(edit))/window",
                                                    body: play, evidence: .accessRefusal))
        guard page.valid(for: edit, at: position) else { throw NativeRequestError.undecodable }
        return page
    }

    func checkpoint(_ edit: StorySavedEdit, revision: UInt64, window: StoryWindow,
                    at position: UInt64) async throws -> UInt64 {
        guard canManage, edit.valid, revision < UInt64(Int64.max), window.valid(for: edit, at: window.start_ms),
              (window.start_ms...window.endMS).contains(position) else { throw NativeRequestError.invalidPath }
        let request = Checkpoint(expected_revision: revision, reel_id: window.reel.id, position_ms: position)
        let next: UInt64 = try await json(.json(.put, path: "\(path(edit))/checkpoint",
                                               body: request, evidence: .accessRefusal))
        guard next == revision + 1 else { throw NativeRequestError.stale }
        return next
    }
}
