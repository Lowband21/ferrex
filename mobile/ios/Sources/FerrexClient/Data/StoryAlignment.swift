import Foundation
import FerrexFoundation

struct StoryAdjustment: Equatable {
    let before: StoryManifest.Scene
    let after: StoryManifest.Scene
}

struct StoryProposal: Decodable {
    struct Suggestion: Decodable {
        struct Candidate: Decodable {
            let start_ms: UInt64
            let end_ms: UInt64
        }
        let scene: UInt16
        let status: String
        let candidate: Candidate?
    }
    let suggestions: [Suggestion]
    let revised: StoryManifest?

    /// A projection can change only the exact edition and candidate times.
    /// Missing audio, partial matches, new links and reordered cuts all fail.
    func adjustments(from original: StoryManifest) throws -> [StoryAdjustment] {
        guard let revised, original.canCompare, revised.canCompare,
              revised.editions[0].work == original.editions[0].work,
              revised.editions[0] != original.editions[0] else { throw StoryImportError.otherCut }
        let before = original.instructions
        let after = revised.instructions
        let oldLinks = before.links ?? []
        let newLinks = after.links ?? []
        guard suggestions.count == before.scenes.count, after.scenes.count == before.scenes.count,
              (before.order ?? []) == (after.order ?? []), oldLinks.count == newLinks.count else {
            throw StoryImportError.otherCut
        }
        for (old, new) in zip(oldLinks, newLinks) {
            guard old.trigger == new.trigger, old.replay == new.replay,
                  (old.requires ?? []) == (new.requires ?? []) else { throw StoryImportError.otherCut }
        }
        return try suggestions.enumerated().map { index, suggestion in
            let projected = after.scenes[index]
            guard Int(suggestion.scene) == index, suggestion.status == "matched",
                  let range = suggestion.candidate, range.start_ms == projected.start_ms,
                  range.end_ms == projected.end_ms else { throw StoryImportError.otherCut }
            return StoryAdjustment(before: before.scenes[index], after: projected)
        }
    }
}

extension StoryManifest {
    var canCompare: Bool {
        editions.count == 1 && editions[0].work.kind != .unknown && instructions.scenes.count <= 256
            && durationMS != nil
    }
}

extension StoryConnection {
    private struct Align: Encodable {
        let manifest: StoryManifest
        let source: UInt16
        let target: StoryBinding
    }

    func compare(_ manifest: StoryManifest, target: StorySource) async throws -> (StoryImport, [StoryAdjustment]) {
        guard canManage, target.can_manage == true, target.enabled, manifest.canCompare else {
            throw NativeRequestError.notReady
        }
        let binding = StoryBinding(file_id: target.file_id, revision: target.revision)
        let request = Align(manifest: manifest, source: 0, target: binding)
        let proposal: StoryProposal = try await json(.json(.post, path: "api/v1/story/edits/align",
            body: request, evidence: .accessRefusal), limit: StoryManifest.maxBytes + 64 * 1024)
        let adjustments = try proposal.adjustments(from: manifest)
        guard let revised = proposal.revised else { throw StoryImportError.otherCut }
        return (StoryImport(manifest: revised, sources: [binding], name: "Adapted edit"), adjustments)
    }
}
