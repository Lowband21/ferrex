import Foundation
import XCTest
import FerrexFoundation
@testable import FerrexClient

final class StoryScenePickerTests: XCTestCase {
    private func manifest(order: [UInt16] = [1, 0, 1]) -> StoryManifest {
        let works: [StoryManifest.Work] = [
            .init(kind: .movie, tmdb_id: 1, series_tmdb_id: nil, season: nil, episode: nil),
            .init(kind: .episode, tmdb_id: nil, series_tmdb_id: 2, season: 3, episode: 4)
        ]
        let editions = works.enumerated().map { index, work in
            StoryManifest.Edition(work: work, sha256: String(repeating: "\(index)", count: 64), duration_ms: 120_000)
        }
        let instructions = StoryManifest.Instructions(scenes: [
            .init(source: 0, start_ms: 91_000, end_ms: 91_500),
            .init(source: 1, start_ms: 68_000, end_ms: 69_250)
        ], order: order, links: [.init(trigger: 0, requires: [], replay: [1])])
        return StoryManifest(version: 1, editions: editions, instructions: instructions)
    }

    func testScenePickerExpandsRepeatedReferencesOnTheEditTimelineAndRejectsBrokenSummaries() throws {
        func edit(_ duration: UInt64) -> StorySavedEdit {
            .init(id: UUID(), name: "Mixed", duration_ms: duration, links: 1, position_ms: 0, revision: 2)
        }
        let picker = try StoryScenePicker(edit: edit(3_000), manifest: manifest())
        XCTAssertEqual(picker.scenes.map(\.id), [0, 1, 2])
        XCTAssertEqual(picker.scenes.map(\.positionMS), [0, 1_250, 1_750])
        XCTAssertEqual(picker.scenes.map(\.time), ["00:00", "00:01.250", "00:01.750"])
        XCTAssertEqual(picker.scenes.map(\.episode), ["S3 E4", nil, "S3 E4"])
        XCTAssertEqual(StoryScenePicker.Start(id: 4, positionMS: 3_603_005, episode: nil).time, "1:00:03.005")
        XCTAssertThrowsError(try StoryScenePicker(edit: edit(3_001), manifest: manifest()))
        XCTAssertThrowsError(try StoryScenePicker(edit: edit(3_000), manifest: manifest(order: [1, 3, 0])))
        XCTAssertThrowsError(try StoryScenePicker(edit: edit(0), manifest: manifest(order: [])))
    }

    @MainActor
    func testChoosingASceneRequiresAFreshConfirmationAndUsesOnlyTheExplicitWindow() async throws {
        let owner = StoryTestOwner()
        let story = StoryController(owner: owner)
        defer { story.retire() }
        let id = UUID()
        let path = "api/v1/story/edits/\(id.uuidString.lowercased())"
        let document = String(decoding: try manifest().portableData(), as: UTF8.self)
        var calls = [String]()
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            let payload: String
            switch request.path {
            case "api/v1/story/source/\(owner.file.uuidString.lowercased())":
                payload = #"{"file_id":"\#(owner.file)","revision":"current","enabled":true,"can_manage":true}"#
            case "api/v1/story/edits":
                payload = """
                {"edits":[{"id":"\(id)","name":"Mixed","duration_ms":3000,"links":1,"position_ms":400,"revision":7},
                          {"id":"\(UUID())","name":"Links","duration_ms":0,"links":1,"position_ms":0,"revision":0}]}
                """
            case path:
                XCTAssertEqual(request.method, .get)
                calls.append("manifest")
                payload = document
            case "\(path)/window":
                XCTAssertEqual(request.method, .post)
                calls.append("window")
                guard case .json(let data) = request.body else { throw NativeRequestError.invalidPath }
                let body = try JSONSerialization.jsonObject(with: data) as? [String: Any]
                XCTAssertEqual(body?["start_ms"] as? Int, 1_750)
                XCTAssertEqual(body?["include_unseen"] as? Bool, true)
                XCTAssertEqual(body?["expected_revision"] as? Int, 7)
                return NativeResponse(status: 409, body: Data())
            default:
                XCTFail("Unexpected progress or media request")
                throw NativeRequestError.invalidPath
            }
            return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
        })
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { story.available }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        story.listEdits()
        try await playerEventually { story.edits != nil }
        let edit = try XCTUnwrap(story.edits?.first)
        story.browseScenes(try XCTUnwrap(story.edits?.last))
        XCTAssertFalse(story.busy)
        story.browseScenes(edit)
        try await playerEventually { story.scenePicker != nil }
        let first = try XCTUnwrap(story.scenePicker)
        story.closeScenes()
        XCTAssertNil(story.scenePicker)
        XCTAssertEqual(story.edits?.first, edit)
        story.browseScenes(edit)
        try await playerEventually { story.scenePicker != nil }
        let second = try XCTUnwrap(story.scenePicker)
        story.playScene(index: 1, in: first.id)
        story.playScene(index: 3, in: second.id)
        XCTAssertEqual(calls, ["manifest", "manifest"])
        XCTAssertFalse(story.busy)
        story.playScene(index: 2, in: second.id)
        try await playerEventually { !story.busy }
        XCTAssertEqual(calls, ["manifest", "manifest", "window"])
        XCTAssertNil(story.scenePicker)
        XCTAssertNil(story.edits)
        XCTAssertNil(story.engine)
        XCTAssertNotNil(story.notice)
        story.leave()
        XCTAssertEqual(owner.returned, [true])
    }
}
