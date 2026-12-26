import Foundation
import XCTest
import FerrexFoundation
@testable import FerrexClient

final class StoryCutTests: XCTestCase {
    func testLastReplayExpiresAfterTenMinutesAndOnlyAppliesToItsSourceAndConsent() {
        let source = StorySource(file_id: UUID(), revision: "A", enabled: true, can_manage: true)
        let reel = StoryReel(id: UUID(), bytes: 10_000, duration_ms: 1_500, clips: 2, next_offset: nil, moments: nil)
        let start = ContinuousClock.now
        let last = StoryLastReplay(reel, source: source, at: start)
        XCTAssertEqual(last.id, reel.id)
        XCTAssertEqual(last.clips, 2)
        XCTAssertEqual(last.durationMS, 1_500)
        XCTAssertTrue(last.usable(for: source, at: start.advanced(by: .seconds(599))))
        XCTAssertFalse(last.usable(for: source, at: start.advanced(by: .seconds(600))))
        XCTAssertFalse(last.usable(for: .init(file_id: UUID(), revision: "A", enabled: true, can_manage: true)))
        XCTAssertFalse(last.usable(for: .init(file_id: source.file_id, revision: "B", enabled: true, can_manage: true)))
        XCTAssertFalse(last.usable(for: .init(file_id: source.file_id, revision: "A", enabled: false, can_manage: true)))
        XCTAssertFalse(last.usable(for: .init(file_id: source.file_id, revision: "A", enabled: true, can_manage: false)))
        XCTAssertFalse(last.usable(for: nil))
    }

    @MainActor
    func testPlaybackOnlyLoginCannotCopyAReplay() async {
        let pin = StoryConnection(canManage: false, requireCurrent: {}, send: { _ in
            XCTFail("PIN must not transmit a replay reference")
            return NativeResponse(status: 403)
        })
        do {
            _ = try await pin.replayScenes(UUID())
            XCTFail("Expected management guard")
        } catch {
            XCTAssertEqual(error as? NativeRequestError, .notReady)
        }
    }

    func testCrossEpisodeScenesPreserveOrderAndStaleSourcesCannotPartiallyAppend() throws {
        let source = StorySource(file_id: UUID(), revision: "current", enabled: true, can_manage: true)
        let earlier = StoryBinding(file_id: UUID(), revision: "other")
        let parts = StoryManifest.Instructions(scenes: [
            .init(source: 0, start_ms: 1_000, end_ms: 2_000),
            .init(source: 0, start_ms: 60_000, end_ms: 62_000),
        ], order: [1, 0, 1], links: [])
        let cut = StoryLocalCut(sources: [earlier], instructions: parts)
        var draft = StoryDraft()
        XCTAssertTrue(draft.append(cut, to: source, durationMS: 5_000))
        XCTAssertEqual(draft.additional, [earlier])
        XCTAssertEqual(draft.scenes.map(\.source), [1, 1, 1])
        XCTAssertEqual(draft.scenes.map(\.start_ms), [60_000, 1_000, 60_000])
        XCTAssertNil(draft.instructions(callback: false))
        let original = draft.scenes
        let mixed = StoryLocalCut(sources: [
            .init(file_id: UUID(), revision: "third"), .init(file_id: earlier.file_id, revision: "stale")
        ], instructions: .init(scenes: [
            .init(source: 0, start_ms: 1_000, end_ms: 2_000),
            .init(source: 1, start_ms: 2_000, end_ms: 3_000)
        ], order: [0, 1], links: []))
        XCTAssertFalse(draft.append(mixed, to: source, durationMS: 2_000))
        XCTAssertFalse(draft.append(cut, to: source, durationMS: 4_999))
        let links = StoryLocalCut(sources: [earlier], instructions: .init(
            scenes: parts.scenes, order: parts.order, links: [.init(trigger: 1, requires: [], replay: [0])]))
        XCTAssertFalse(draft.append(links, to: source, durationMS: 5_000))
        XCTAssertEqual(draft.scenes, original)
        XCTAssertEqual(draft.additional, [earlier])
        XCTAssertTrue(draft.append(endingAt: 4_000))
        let callback = try XCTUnwrap(draft.instructions(callback: true))
        XCTAssertEqual(callback.links?.first?.trigger, 3)
        XCTAssertEqual(callback.links?.first?.replay, [0, 1, 2])
        XCTAssertEqual(callback.scenes.last?.source, 0)
        draft.undo()
        draft.undo()
        draft.undo()
        XCTAssertEqual(draft.additional, [earlier])
        draft.undo()
        XCTAssertTrue(draft.additional.isEmpty)
        XCTAssertTrue(draft.scenes.isEmpty)
    }

    @MainActor
    func testAuthorCopiesOnlyOrderedScenesFromAccessibleFullCutsAndSavesBothBindings() async throws {
        let owner = StoryTestOwner()
        let story = StoryController(owner: owner)
        defer { story.retire() }
        let previous = StoryBinding(file_id: UUID(), revision: "previous")
        let current = StoryBinding(file_id: owner.file, revision: "current")
        let cutID = UUID()
        let copyID = UUID()
        var calls = [String]()
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            let payload: String
            switch request.path {
            case "api/v1/story/source/\(owner.file.uuidString.lowercased())":
                payload = #"{"file_id":"\#(owner.file)","revision":"current","enabled":true,"can_manage":true}"#
            case "api/v1/story/edits" where request.method == .get:
                if request.query.isEmpty {
                    calls.append("list")
                    payload = """
                    {"edits":[{"id":"\(cutID)","name":"First","duration_ms":2000,"links":1,"position_ms":500,"revision":2},
                              {"id":"\(UUID())","name":"Links","duration_ms":0,"links":1,"position_ms":0,"revision":1}]}
                    """
                } else {
                    XCTAssertEqual(request.query, [.init("file_id", owner.file.uuidString.lowercased())])
                    payload = #"{"edits":[]}"#
                }
            case "api/v1/story/edits/\(cutID.uuidString.lowercased())/scenes":
                XCTAssertEqual(request.method, .get)
                calls.append("scenes")
                let draft = StoryLocalCut(sources: [previous], instructions: .init(
                    scenes: [.init(source: 0, start_ms: 18_000, end_ms: 20_000)], order: [0], links: []))
                payload = String(decoding: try JSONEncoder().encode(draft), as: UTF8.self)
            case "api/v1/story/edits/draft":
                calls.append("draft")
                guard case .json(let body) = request.body else { throw NativeRequestError.invalidPath }
                let cut = try JSONDecoder().decode(StoryLocalCut.self, from: body)
                XCTAssertEqual(cut.sources, [current, previous])
                XCTAssertEqual(cut.instructions.scenes.map(\.source), [1, 0])
                XCTAssertEqual(cut.instructions.links, [])
                XCTAssertEqual(cut.instructions.order, [0, 1])
                let editions = ["a", "b"].map { key in
                    StoryManifest.Edition(work: .init(kind: .unknown, tmdb_id: nil, series_tmdb_id: nil, season: nil, episode: nil),
                                          sha256: String(repeating: key, count: 64), duration_ms: 120_000)
                }
                let manifest = StoryManifest(version: 1, editions: editions, instructions: cut.instructions)
                payload = String(decoding: try manifest.portableData(), as: UTF8.self)
                XCTAssertFalse(payload.contains("file_id"))
                XCTAssertFalse(payload.contains("position_ms"))
            case "api/v1/story/edits" where request.method == .post:
                calls.append("save")
                guard case .json(let body) = request.body else { throw NativeRequestError.invalidPath }
                let fields = try JSONSerialization.jsonObject(with: body) as? [String: Any]
                XCTAssertEqual(fields?["name"] as? String, "Combined")
                XCTAssertNil(fields?["position_ms"])
                payload = #"{"id":"\#(copyID)","name":"Combined","duration_ms":14000,"links":0,"position_ms":0,"revision":1}"#
            default: throw NativeRequestError.invalidPath
            }
            return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
        })
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { story.available }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        story.listEdits()
        try await playerEventually { story.edits != nil }
        story.compose()
        story.draft.name = "Combined"
        story.browseCuts()
        try await playerEventually { story.cuts != nil }
        XCTAssertEqual(story.cuts?.map(\.id), [cutID])
        story.addScenes(try XCTUnwrap(story.cuts?.first))
        try await playerEventually { !story.busy && story.cuts == nil }
        story.endScene()
        story.saveDraft(callback: false)
        try await playerEventually { !story.busy }
        XCTAssertEqual(calls, ["list", "scenes", "draft", "save"])
        XCTAssertEqual(story.edits?.map(\.id), [copyID])
        XCTAssertTrue(story.draft.additional.isEmpty)
    }
}
