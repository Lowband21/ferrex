import Foundation
import XCTest
@testable import FerrexFoundation
@testable import FerrexClient

@MainActor
final class StoryTestOwner: StoryOwner {
    let file = UUID()
    var active: UUID?
    var returned = [Bool]()
    var allowAudio = false
    var positionMS: UInt64 = 54_321
    var attempt = UUID()
    var settled = true
    var captions: String?
    var audio: String?

    func pausedStory(file: UUID) -> (attempt: UUID, positionMS: UInt64, captions: String?, audio: String?)? {
        guard self.file == file, settled, active == nil else { return nil }
        return (attempt, positionMS, captions, audio)
    }

    func holdForStory(file: UUID) -> (token: UUID, positionMS: UInt64)? {
        guard self.file == file, active == nil else { return nil }
        let id = UUID()
        active = id
        return (id, positionMS)
    }

    func ownsStoryHold(_ token: UUID) -> Bool { active == token }
    func storyLanguages(_ token: UUID) -> (captions: String?, audio: String?) {
        active == token ? (captions, audio) : (nil, nil)
    }
    func activateStoryAudio(_ token: UUID) -> Bool { allowAudio && active == token }
    func endStoryHold(_ token: UUID, resume: Bool) {
        guard active == token else { return }
        active = nil
        returned.append(resume)
    }
}

final class StoryTests: XCTestCase {
    @MainActor
    func testEmptyPersonalReplayExplainsNextStepsAndNeverEchoesAnUnknownReason() throws {
        let fallback = "No matching scenes in the parts you've played."
        let answers = [
            (#"{"reel":null,"reason":"no_coverage"}"#, "Watch for a while with Story on, then try again."),
            (#"{"reel":null,"reason":"no_dialogue"}"#, "No timed dialogue was found in the parts you’ve watched. Try Catch me up."),
            (#"{"reel":null,"reason":"no_recent_line"}"#, "Play through the line, then try again within 15 seconds."),
            (#"{"reel":null,"reason":"audio_unavailable"}"#, "Story couldn’t match your audio language in every clip. Choose another audio track to try again."),
            (#"{"reel":null,"reason":"no_match"}"#, fallback),
            (#"{"reel":null,"reason":"untrusted detail"}"#, fallback),
            (#"{"reel":null}"#, fallback),
            ("{}", fallback)
        ]
        for (payload, message) in answers {
            let result = try JSONDecoder().decode(StoryConnection.PreviewResult.self, from: Data(payload.utf8))
            XCTAssertNil(result.reel)
            XCTAssertEqual(result.emptyNotice, message)
        }
    }

    @MainActor
    func testOnlyAnUnmatchedCallbackCanOfferBoundedLiteralChoices() throws {
        func decode(_ payload: String) throws -> StoryConnection.PreviewResult {
            try JSONDecoder().decode(StoryConnection.PreviewResult.self, from: Data(payload.utf8))
        }
        let labels = ["quarry", "the post office", String(repeating: "é", count: 48)]
        func choices(_ values: [String]) throws -> StoryConnection.PreviewResult {
            let list = String(decoding: try JSONEncoder().encode(values), as: UTF8.self)
            return try decode(#"{"reel":null,"reason":"no_match","suggestions":{"phrases":\#(list)}}"#)
        }
        let result = try choices(labels)
        XCTAssertEqual(try choices(["quarry"]).suggestedPhrases(for: .callback), ["quarry"])
        XCTAssertEqual(result.suggestedPhrases(for: .callback), labels)
        XCTAssertNil(result.suggestedPhrases(for: .recap))
        XCTAssertNil(result.suggestedPhrases(for: .thread))
        XCTAssertFalse(String(reflecting: result).contains(labels[0]))
        for invalid in [[], ["x", "x"], ["a", "b", "c", "d"], [" "], ["a\nb"], [String(repeating: "é", count: 49)]] {
            XCTAssertNil(try choices(invalid).suggestedPhrases(for: .callback))
        }
        for invalid in [
            #"{"reel":null,"reason":"no_match"}"#,
            #"{"reel":null,"reason":"no_match","suggestions":{"phrases":[12]}}"#,
            #"{"reel":null,"reason":"no_dialogue","suggestions":{"phrases":["one"]}}"#,
            #"{"reel":null,"reason":"unknown","suggestions":{"phrases":["one"]}}"#,
            #"{"reel":null,"suggestions":{"phrases":["one"]}}"#
        ] {
            XCTAssertNil(try decode(invalid).suggestedPhrases(for: .callback))
        }
        let reel = #"{"id":"\#(UUID())","bytes":42,"duration_ms":3000,"clips":1}"#
        let success = try decode(#"{"reel":\#(reel),"reason":"no_match","suggestions":{"phrases":["one"]}}"#)
        XCTAssertNil(success.suggestedPhrases(for: .callback))
        XCTAssertNotNil(try decode(#"{"reel":\#(reel),"suggestions":42}"#).reel)
    }

    func testSceneOriginsUseExclusiveCumulativeEndsAndNeverGuessAnEpisode() throws {
        let first = StoryMoment(until_ms: 5_000, source_ms: 123_999, season: 1, episode: 2)
        let last = StoryMoment(until_ms: 9_000, source_ms: 123_000, season: nil, episode: nil)
        func reel(_ moments: [StoryMoment]?) -> StoryReel {
            StoryReel(id: UUID(), bytes: 42_000, duration_ms: 9_000, clips: 2, next_offset: nil, moments: moments)
        }
        let replay = reel([first, last])
        XCTAssertTrue(replay.valid)
        XCTAssertEqual(replay.origin(at: 0)?.label, "S1 E2 · 02:03")
        XCTAssertEqual(replay.origin(at: 4_999), first)
        XCTAssertEqual(replay.origin(at: 5_000)?.label, "Earlier · 02:03")
        XCTAssertEqual(replay.origin(at: 8_999), last)
        XCTAssertNil(replay.origin(at: 9_000))
        XCTAssertEqual(replay.sceneStart(from: first, forward: true), 5_000)
        XCTAssertEqual(replay.sceneStart(from: first, forward: false), 0)
        XCTAssertEqual(replay.sceneStart(from: last, forward: false), 0)
        XCTAssertNil(replay.sceneStart(from: last, forward: true))
        let middle = StoryMoment(until_ms: 6_700, source_ms: 50_000, season: 1, episode: 3)
        let three = StoryReel(id: UUID(), bytes: 42_000, duration_ms: 9_000, clips: 3, next_offset: nil,
                              moments: [first, middle, last])
        XCTAssertEqual(three.sceneStart(from: last, forward: false), 5_000)
        XCTAssertEqual(three.sceneStart(from: middle, forward: true), 6_700)
        XCTAssertNil(replay.sceneStart(from: middle, forward: true))
        XCTAssertNil(reel([last, first]).sceneStart(from: last, forward: false))
        XCTAssertTrue(reel(nil).valid)
        XCTAssertTrue(reel([]).valid)
        let old = #"{"id":"\#(UUID())","bytes":42000,"duration_ms":9000,"clips":2}"#
        let legacy = try JSONDecoder().decode(StoryReel.self, from: Data(old.utf8))
        XCTAssertTrue(legacy.valid)
        XCTAssertNil(legacy.origin(at: 0))
        XCTAssertNil(legacy.sceneStart(from: first, forward: false))
        XCTAssertFalse(reel([last]).valid)
        XCTAssertFalse(reel([last, first]).valid)
        XCTAssertFalse(reel([last, last]).valid)
        XCTAssertTrue(reel([.init(until_ms: 1, source_ms: 604_800_000, season: 0, episode: 32_767), last]).valid)
        let invalid: [StoryMoment] = [
            .init(until_ms: 0, source_ms: 0, season: nil, episode: nil),
            .init(until_ms: 1, source_ms: 604_800_001, season: 1, episode: 2),
            .init(until_ms: 1, source_ms: 0, season: nil, episode: 2),
            .init(until_ms: 1, source_ms: 0, season: 4, episode: nil),
            .init(until_ms: 1, source_ms: 0, season: 32_768, episode: 1),
            .init(until_ms: 1, source_ms: 0, season: 4, episode: 32_768),
        ]
        for marker in invalid { XCTAssertFalse(reel([marker, last]).valid) }
        let edit = StorySavedEdit(id: UUID(), name: "Test", duration_ms: 9_000, links: 0, position_ms: 0, revision: 1)
        XCTAssertFalse(StoryWindow(start_ms: 0, total_ms: 9_000, next_ms: nil, reel: replay).valid(for: edit, at: 0))
        XCTAssertTrue(StoryWindow(start_ms: 0, total_ms: 9_000, next_ms: nil, reel: reel([])).valid(for: edit, at: 0))
    }

    func testOnlyLanguageTagsReachStoryRequests() {
        for tag in ["en", "eng", "sr-Latn-RS", "es-419", "zh-Hans"] {
            XCTAssertEqual(StoryConnection.languageCode(tag), tag)
        }
        XCTAssertEqual(StoryConnection.languageCode("pt_BR"), "pt-BR")
        for tag in ["", "und", "ZXX", "mul", "English", "en-", "en--US", "日本語", "pt /BR", "en\nUS",
                    "fr-" + String(repeating: "a", count: 30)] {
            XCTAssertNil(StoryConnection.languageCode(tag))
        }
    }

    func testOnlyContinuousIntervalsSurviveResumeSeekPauseAndStall() {
        var evidence = StoryEvidence()
        func play(_ position: UInt64, at clock: UInt64, rate: Double = 1) -> StorySpan? {
            evidence.sample(.init(positionUS: position, clockUS: clock, rate: rate))
        }
        XCTAssertNil(play(80_000_020, at: 500_000))
        XCTAssertNil(play(80_500_501, at: 1_000_000))
        XCTAssertEqual(play(142_000_000, at: 1_500_000), StorySpan(start_ms: 80_001, end_ms: 80_500))
        XCTAssertNil(play(142_500_000, at: 2_000_000))
        XCTAssertEqual(play(143_000_000, at: 6_000_000), StorySpan(start_ms: 142_000, end_ms: 142_500))
        XCTAssertNil(play(143_025_000, at: 6_025_000))
        XCTAssertNil(evidence.interrupt())
        XCTAssertNil(play(10_000_000, at: 7_000_000))
        XCTAssertNil(play(10_250_000, at: 7_250_000))
        XCTAssertEqual(play(10_500_000, at: 7_500_000, rate: 2), StorySpan(start_ms: 10_000, end_ms: 10_250))
        XCTAssertNil(evidence.interrupt())
        for second in 0..<15 { XCTAssertNil(play(UInt64(second * 1_000_000), at: UInt64(second * 1_000_000))) }
        XCTAssertEqual(play(15_000_000, at: 15_000_000), StorySpan(start_ms: 0, end_ms: 15_000))
        XCTAssertNil(evidence.interrupt())
        for second in 0..<15 {
            XCTAssertNil(play(UInt64(second * 1_000_000 + 444), at: UInt64(second * 1_000_000)))
        }
        XCTAssertEqual(play(15_000_444, at: 15_000_000), StorySpan(start_ms: 1, end_ms: 15_000))
        XCTAssertNil(play(15_500_444, at: 15_500_000))
        XCTAssertEqual(evidence.interrupt(), StorySpan(start_ms: 15_000, end_ms: 15_500))
    }

    func testRepeatedLocalDecoderPollsNeitherInventTimeNorLoseTheNextPicture() {
        var evidence = StoryEvidence()
        for tick in 0...8 {
            let now = UInt64(tick * 100_000)
            let decoded = UInt64((tick / 3) * 300_000 + 42_000_000)
            XCTAssertNil(evidence.sample(.init(positionUS: decoded, clockUS: now, rate: 1)))
        }
        let stalled = evidence.sample(.init(positionUS: 42_600_000, clockUS: 1_100_000, rate: 1))
        XCTAssertEqual(stalled, StorySpan(start_ms: 42_000, end_ms: 42_600))
        XCTAssertNil(evidence.interrupt())
    }

    @MainActor
    func testAuthenticatedMP4IsBoundedExactAndDroppedAfterAccountChange() async throws {
        let reel = StoryReel(id: UUID(), bytes: 700_000, duration_ms: 20_000, clips: 3, next_offset: nil, moments: nil)
        var current = true
        var count = 0
        let connection = StoryConnection(canManage: false, requireCurrent: {
            if !current { throw NativeRequestError.stale }
        }, send: { request in
            count += 1
            XCTAssertEqual(request.path, "api/v1/story/reels/\(reel.id.uuidString.lowercased())")
            XCTAssertEqual(request.maximumResponseBytes, 2)
            XCTAssertEqual(request.headers["Range"], "bytes=5-6")
            XCTAssertEqual(request.headers["Accept-Encoding"], "identity")
            XCTAssertEqual(request.evidence, .accessRefusal)
            if count == 3 { current = false }
            return NativeResponse(status: count == 2 ? 200 : 206, headers: [
                "Content-Type": "video/mp4", "Content-Range": "bytes 5-6/700000", "Content-Length": "2",
            ], body: Data([3, 4]))
        })
        let chunk = try await connection.chunk(reel, first: 5, last: 6)
        XCTAssertEqual(chunk.length, 700_000)
        XCTAssertEqual(chunk.bytes, Data([3, 4]))
        do { _ = try await connection.chunk(reel, first: 0, last: 512 * 1024); XCTFail() }
        catch { XCTAssertEqual(error as? NativeRequestError, .invalidPath) }
        do { _ = try await connection.setEnabled(true, file: UUID()); XCTFail() }
        catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }
        for failure in [NativeRequestError.undecodable, .stale] {
            do { _ = try await connection.chunk(reel, first: 5, last: 6); XCTFail() }
            catch { XCTAssertEqual(error as? NativeRequestError, failure) }
        }
        XCTAssertEqual(count, 3)
    }

    @MainActor
    func testPlayerHoldsOriginalClockRefreshesConsentAndOnlyRestoresCurrentOwner() async throws {
        let owner = StoryTestOwner()
        let story = StoryController(owner: owner)
        var enabled = false
        var previews = 0
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            let payload: String
            switch request.path {
            case "api/v1/story/source/\(owner.file.uuidString.lowercased())":
                let revision = enabled ? "fresh" : "off"
                payload = #"{"file_id":"\#(owner.file)","file_revision":"same","enabled":\#(enabled),"revision":"\#(revision)","can_manage":true}"#
            case "api/v1/story/settings":
                XCTAssertEqual(request.method, .put)
                XCTAssertFalse(request.replayAfterRefresh)
                enabled = true
                payload = #"{"enabled":true}"#
            case "api/v1/story/preview":
                XCTAssertFalse(request.replayAfterRefresh)
                guard case .json(let body) = request.body else { throw NativeRequestError.undecodable }
                let json = try JSONSerialization.jsonObject(with: body) as? [String: Any]
                XCTAssertEqual(json?["position_ms"] as? Int, 54_321)
                XCTAssertEqual(json?["revision"] as? String, "fresh")
                XCTAssertEqual(json?["mode"] as? String, "callback")
                XCTAssertNil(json?["audio_language"])
                previews += 1
                payload = #"{"reel":null}"#
            default:
                XCTFail("Unexpected ordinary playback request")
                throw NativeRequestError.invalidPath
            }
            return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
        })
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { story.source?.revision == "off" }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        story.setEnabled(true)
        try await playerEventually { story.source?.revision == "fresh" }
        story.preview(.callback)
        try await playerEventually { previews == 1 && !story.busy }
        XCTAssertNil(story.engine)
        XCTAssertEqual(story.notice, "No matching scenes in the parts you've played.")
        story.leave()
        story.leave()
        XCTAssertEqual(owner.returned, [true])
        story.present()
        story.retire()
        XCTAssertEqual(owner.returned, [true, false])
        XCTAssertNil(story.source)
        XCTAssertFalse(story.showing)
    }

    @MainActor
    func testThreadBrowserUsesPlayedDialogueAtTheHoldAndClearsPhrasesOnDismissal() async throws {
        let owner = StoryTestOwner()
        owner.audio = "it"
        owner.captions = "fr"
        let story = StoryController(owner: owner)
        defer { story.retire() }
        var previews = 0
        let connection = StoryConnection(canManage: false, requireCurrent: {}, send: { request in
            let payload: String
            if request.path.hasPrefix("api/v1/story/source/") {
                payload = #"{"file_id":"\#(owner.file)","revision":"rev","enabled":true}"#
            } else {
                XCTAssertFalse(request.replayAfterRefresh)
                XCTAssertEqual(request.method, .post)
                guard case .json(let body) = request.body,
                      let json = try JSONSerialization.jsonObject(with: body) as? [String: Any] else {
                    throw NativeRequestError.invalidPath
                }
                XCTAssertEqual(json["mode"] as? String, "thread")
                XCTAssertEqual(json["position_ms"] as? Int, 54_321)
                XCTAssertEqual(json["revision"] as? String, "rev")
                XCTAssertEqual(json["offset"] as? Int, 0)
                XCTAssertEqual(json["audio_language"] as? String, "it")
                XCTAssertEqual(json["language"] as? String, "fr")
                if request.path == "api/v1/story/threads" {
                    XCTAssertNil(json["query"])
                    payload = #"{"phrases":["the station","white roses"]}"#
                } else {
                    XCTAssertEqual(request.path, "api/v1/story/preview")
                    XCTAssertEqual(json["query"] as? String, "white roses")
                    payload = #"{"reel":null}"#
                    previews += 1
                }
            }
            return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
        })
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { story.source != nil }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        story.query = "typed query"
        story.browseThreads()
        try await playerEventually { story.threads.count == 2 && !story.busy }
        story.chooseThread(-1)
        XCTAssertFalse(story.busy)
        story.chooseThread(1)
        try await playerEventually { previews == 1 && !story.busy }
        XCTAssertEqual(story.query, "typed query")
        story.closeThreads()
        XCTAssertTrue(story.threads.isEmpty)
        story.browseThreads()
        try await playerEventually { story.threads.count == 2 }
        story.leave()
        XCTAssertTrue(story.threads.isEmpty)
    }

    @MainActor
    func testMissedCallbackWaitsForAnExplicitThreadChoiceAtTheSameHold() async throws {
        let owner = StoryTestOwner()
        let story = StoryController(owner: owner)
        defer { story.retire() }
        var modes = [String]()
        let connection = StoryConnection(canManage: false, requireCurrent: {}, send: { request in
            let payload: String
            if request.path.hasPrefix("api/v1/story/source/") {
                payload = #"{"file_id":"\#(owner.file)","revision":"rev","enabled":true}"#
            } else {
                guard request.path == "api/v1/story/preview", case .json(let body) = request.body,
                      let json = try JSONSerialization.jsonObject(with: body) as? [String: Any],
                      let mode = json["mode"] as? String else {
                    XCTFail("A suggestion must not fetch a reel or another list")
                    throw NativeRequestError.invalidPath
                }
                modes.append(mode)
                XCTAssertEqual(json["position_ms"] as? Int, 54_321)
                XCTAssertEqual(json["offset"] as? Int, 0)
                if mode == "thread" {
                    XCTAssertEqual(json["query"] as? String, "blue boat")
                    payload = #"{"reel":null,"reason":"no_match","suggestions":{"phrases":["ignored"]}}"#
                } else {
                    XCTAssertNil(json["query"])
                    payload = #"{"reel":null,"reason":"no_match","suggestions":{"phrases":["quarry","blue boat"]}}"#
                }
            }
            return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
        })
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { story.source != nil }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        story.query = "typed query"
        story.preview(.callback)
        try await playerEventually { !story.busy }
        XCTAssertEqual(modes, ["callback"])
        XCTAssertNil(story.engine)
        XCTAssertEqual(story.threads, ["quarry", "blue boat"])
        XCTAssertEqual(story.notice, "No clear match. Choose a phrase to replay earlier mentions.")
        story.closeThreads()
        XCTAssertTrue(story.threads.isEmpty)
        XCTAssertNil(story.notice)
        XCTAssertTrue(story.showing)
        story.preview(.callback)
        try await playerEventually { !story.busy }
        story.chooseThread(1)
        try await playerEventually { !story.busy }
        XCTAssertEqual(modes, ["callback", "callback", "thread"])
        XCTAssertEqual(story.query, "typed query")
        XCTAssertEqual(story.threads, ["quarry", "blue boat"])
        XCTAssertEqual(story.notice, "No matching scenes in the parts you've played.")
        story.leave()
        XCTAssertTrue(story.threads.isEmpty)
        XCTAssertNil(story.notice)
        XCTAssertEqual(owner.returned, [true])
    }

    @MainActor
    func testThreadResponsesAreBoundedByCountUTF8AndControlCharacters() async throws {
        let source = StorySource(file_id: UUID(), revision: "r", enabled: true, can_manage: false)
        for invalid in [["a", "b", "c", "d", "e", "f", "g"], ["x", "x"], [String(repeating: "é", count: 49)], ["  "], ["a\nb"]] {
            let bytes = try JSONSerialization.data(withJSONObject: ["status": "success", "data": ["phrases": invalid]] as [String: Any])
            let connection = StoryConnection(canManage: false, requireCurrent: {}, send: { _ in NativeResponse(status: 200, body: bytes) })
            do { _ = try await connection.threads(source, at: 50_000, language: nil, audioLanguage: nil); XCTFail() }
            catch { XCTAssertEqual(error as? NativeRequestError, .undecodable) }
        }
    }

    @MainActor
    func testLeavingAnInFlightPreviewCannotChangeAnotherPresentation() async throws {
        let owner = StoryTestOwner()
        let story = StoryController(owner: owner)
        var held: CheckedContinuation<Void, Never>?
        var completed = false
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            if request.path == "api/v1/story/preview" {
                await withCheckedContinuation { held = $0 }
                completed = true
                let body = #"{"status":"success","data":{"reel":null,"reason":"no_match","suggestions":{"phrases":["stale"]}}}"#
                return NativeResponse(status: 200, body: Data(body.utf8))
            }
            XCTAssertTrue(request.path.hasPrefix("api/v1/story/source/"))
            let body = #"{"status":"success","data":{"file_id":"\#(owner.file)","revision":"r","enabled":true,"can_manage":true}}"#
            return NativeResponse(status: 200, body: Data(body.utf8))
        })
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { story.source != nil }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        let first = story.panelID
        story.preview(.callback)
        try await playerEventually { held != nil }
        story.leave()
        defer { held?.resume() }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        XCTAssertNotEqual(story.panelID, first)
        held?.resume()
        held = nil
        try await playerEventually { completed }
        XCTAssertNil(story.notice)
        XCTAssertTrue(story.threads.isEmpty)
        XCTAssertNil(story.engine)
        XCTAssertTrue(story.showing)
        XCTAssertEqual(owner.returned, [true])
        story.retire()
    }

    @MainActor
    func testRapidSeeksKeepOneBoundedReportAndDropPendingEvidenceWhenConsentChanges() async throws {
        let source = StorySource(file_id: UUID(), revision: "r", enabled: true, can_manage: true)
        var held: CheckedContinuation<Void, Never>?
        var batches = [[Int]]()
        var withdrawn = 0
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            XCTAssertEqual(request.path, "api/v1/story/coverage")
            XCTAssertFalse(request.replayAfterRefresh)
            guard case .json(let body) = request.body else { throw NativeRequestError.undecodable }
            let json = try JSONSerialization.jsonObject(with: body) as? [String: Any]
            let spans = try XCTUnwrap(json?["spans"] as? [[String: Int]])
            batches.append(spans.compactMap { $0["start_ms"] })
            await withCheckedContinuation { held = $0 }
            if batches.count > 1 { return NativeResponse(status: 409) }
            let reply = #"{"status":"success","data":{"file_id":"\#(source.file_id)","revision":"r","enabled":true,"can_manage":true}}"#
            return NativeResponse(status: 200, body: Data(reply.utf8))
        })
        let reports = StoryReports(connection: connection, source: source) { _ in withdrawn += 1 }
        defer { held?.resume() }
        reports.enqueue(StorySpan(start_ms: 0, end_ms: 500))
        try await playerEventually { held != nil }
        for start in 1...34 {
            reports.enqueue(StorySpan(start_ms: UInt64(start * 1000), end_ms: UInt64(start * 1000 + 500)))
        }
        held?.resume()
        held = nil
        try await playerEventually { held != nil }
        XCTAssertEqual(batches, [[0], (3...34).map { $0 * 1000 }])
        reports.enqueue(StorySpan(start_ms: 39_000, end_ms: 39_500))
        held?.resume()
        held = nil
        try await playerEventually { withdrawn == 1 }
        XCTAssertEqual(batches.count, 2)
    }

    @MainActor
    func testReplacementCannotCollectAnOpenDecodersSamplesAfterDenialOrRefresh() async throws {
        for denial in [true, false] {
            let owner = StoryTestOwner()
            let story = StoryController(owner: owner)
            defer { story.retire() }
            var revision = "old"
            var reads = 0
            var sent = [String]()
            let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
                if request.path == "api/v1/story/coverage" {
                    guard case .json(let data) = request.body,
                          let json = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                          let bound = json["revision"] as? String else { throw NativeRequestError.invalidPath }
                    sent.append(bound)
                    if bound != revision { return NativeResponse(status: 409) }
                } else {
                    XCTAssertEqual(request.path, "api/v1/story/source/\(owner.file.uuidString.lowercased())")
                    reads += 1
                }
                let payload = #"{"status":"success","data":{"file_id":"\#(owner.file)","revision":"\#(revision)","enabled":true}}"#
                return NativeResponse(status: 200, body: Data(payload.utf8))
            })
            func playInterval() {
                for tick in 0...15 {
                    let time = UInt64(tick) * 1_000_000
                    story.observe(file: owner.file, value: .init(positionUS: time, durationUS: 120_000_000,
                                                                 playing: true, rate: 1, observedAtContinuousUS: time))
                }
            }
            story.follow(file: owner.file, connection: connection)
            try await playerEventually { story.available }
            revision = "replacement"
            if denial { playInterval() } else { story.present() }
            try await playerEventually { story.source == nil }
            XCTAssertFalse(story.showing)
            XCTAssertEqual(owner.returned, denial ? [] : [false])
            story.suspend()
            story.follow(file: owner.file, connection: connection)
            story.present()
            playInterval()
            await Task.yield()
            XCTAssertFalse(story.available)
            XCTAssertEqual(reads, denial ? 1 : 2)
            XCTAssertEqual(sent, denial ? ["old"] : [])
            story.retire()
            story.follow(file: owner.file, connection: connection)
            try await playerEventually { story.source?.revision == "replacement" }
            playInterval()
            try await playerEventually { sent.last == "replacement" }
            XCTAssertEqual(sent, denial ? ["old", "replacement"] : ["replacement"])
        }
    }

    @MainActor
    func testEnrollmentCannotBindAnExistingPlayerToAReplacementFile() async throws {
        for changed in [true, false] {
            let owner = StoryTestOwner()
            let story = StoryController(owner: owner)
            var enabled = false
            let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
                let payload: String
                if request.path == "api/v1/story/settings" {
                    enabled = true
                    payload = #"{"enabled":true}"#
                } else {
                    XCTAssertTrue(request.path.hasPrefix("api/v1/story/source/"))
                    let source = enabled ? "new" : "old"
                    let version = changed ? source : ""
                    payload = #"{"file_id":"\#(owner.file)","file_revision":"\#(version)","enabled":\#(enabled),"revision":"\#(source)","can_manage":true}"#
                }
                return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
            })
            story.follow(file: owner.file, connection: connection)
            try await playerEventually { story.source?.revision == "old" }
            story.present()
            try await playerEventually { story.showing && !story.busy }
            story.setEnabled(true)
            try await playerEventually { enabled && !story.showing }
            XCTAssertNil(story.source)
            XCTAssertEqual(owner.returned, [false])
            story.follow(file: owner.file, connection: connection)
            XCTAssertNil(story.source)
        }
    }

    @MainActor
    func testUnavailableServerNeverHoldsTheFilm() async throws {
        let owner = StoryTestOwner()
        let story = StoryController(owner: owner)
        var requests = 0
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { _ in
            requests += 1
            return NativeResponse(status: 404)
        })
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { requests > 0 }
        story.follow(file: owner.file, connection: connection)
        story.present()
        XCTAssertNil(story.source)
        XCTAssertNil(owner.active)
        XCTAssertEqual(requests, 1)
    }

    @MainActor
    func testBothServerAndLoginMustGrantManagement() async throws {
        for (scope, field) in [(false, ",\"can_manage\":true"), (true, ",\"can_manage\":false"), (true, "")] {
            let owner = StoryTestOwner()
            let story = StoryController(owner: owner)
            let connection = StoryConnection(canManage: scope, requireCurrent: {}, send: { request in
                XCTAssertTrue(request.path.hasPrefix("api/v1/story/source/"))
                let result = #"{"status":"success","data":{"file_id":"\#(owner.file)","revision":"r","enabled":true\#(field)}}"#
                return NativeResponse(status: 200, body: Data(result.utf8))
            })
            story.follow(file: owner.file, connection: connection)
            try await playerEventually { story.source != nil }
            story.present()
            try await playerEventually { story.showing && !story.busy }
            XCTAssertFalse(story.canManage)
            story.listEdits()
            story.setEnabled(false)
            XCTAssertFalse(story.busy)
            XCTAssertTrue(story.source?.enabled == true)
            story.retire()
        }
    }

    @MainActor
    func testEditUsesWindowClockAndChecksRevisionBeforeRequestingTheNextPage() async throws {
        let edit = StorySavedEdit(id: UUID(), name: "Private", duration_ms: 120_000, links: 1,
                                  position_ms: 0, revision: 5)
        let reel = UUID()
        var revision = 5
        var positions = [Int]()
        var pages = [Int]()
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            XCTAssertFalse(request.replayAfterRefresh)
            guard case .json(let body) = request.body,
                  let json = try JSONSerialization.jsonObject(with: body) as? [String: Any] else {
                throw NativeRequestError.undecodable
            }
            XCTAssertEqual(json["expected_revision"] as? Int, revision)
            let payload: String
            if request.path.hasSuffix("/window") {
                let start = try XCTUnwrap(json["start_ms"] as? Int)
                pages.append(start)
                XCTAssertEqual(request.method, .post)
                XCTAssertEqual(json["include_unseen"] as? Bool, true)
                XCTAssertEqual(json["audio_language"] as? String, "es-419")
                XCTAssertEqual(json["language"] as? String, "fr")
                let next = start == 0 ? "90000" : "null"
                let length = start == 0 ? 90_000 : 30_000
                payload = """
                {"start_ms":\(start),"total_ms":120000,"next_ms":\(next),
                 "reel":{"id":"\(reel)","duration_ms":\(length),"clips":2,"bytes":520000}}
                """
            } else {
                XCTAssertTrue(request.path.hasSuffix("/checkpoint"))
                XCTAssertEqual(request.method, .put)
                XCTAssertEqual((json["reel_id"] as? String)?.lowercased(), reel.uuidString.lowercased())
                positions.append(try XCTUnwrap(json["position_ms"] as? Int))
                revision += 1
                payload = String(revision)
            }
            return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
        })
        let clock = StoryEditClock(edit, connection: connection, audioLanguage: "es_419", language: "fr")
        _ = try await clock.load(at: 0)
        clock.observed(elapsedMS: 15_001)
        try await clock.drain()
        clock.observed(elapsedMS: 90_000, force: true)
        _ = try await clock.load(at: 90_000)
        clock.observed(elapsedMS: 5_000, force: true)
        try await clock.drain()
        XCTAssertEqual(pages, [0, 90_000])
        XCTAssertEqual(positions, [15_001, 90_000, 95_000])
        XCTAssertEqual(revision, 8)
    }

    @MainActor
    func testBackDuringPrerollDoesNotMoveTheSavedEditBackwards() async throws {
        let edit = StorySavedEdit(id: UUID(), name: "Private", duration_ms: 54_000,
                                  links: 0, position_ms: 4_499, revision: 3)
        var calls = 0
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            calls += 1
            XCTAssertTrue(request.path.hasSuffix("/window"))
            let body = """
            {"status":"success","data":{"start_ms":4000,"total_ms":54000,
             "reel":{"id":"\(UUID())","duration_ms":50000,"clips":1,"bytes":5000}}}
            """
            return NativeResponse(status: 200, body: Data(body.utf8))
        })
        let clock = StoryEditClock(edit, connection: connection)
        _ = try await clock.load(at: edit.position_ms)
        clock.observed(elapsedMS: 250, force: true)
        try await clock.drain()
        XCTAssertEqual(calls, 1)
    }

    func testEditRejectsGapsExcessPrerollAndWrongWindowDuration() {
        let edit = StorySavedEdit(id: UUID(), name: "Private", duration_ms: 100_000,
                                  links: 0, position_ms: 4_000, revision: 0)
        let reel = StoryReel(id: UUID(), bytes: 510_000, duration_ms: 50_000, clips: 3, next_offset: nil, moments: nil)
        let page = StoryWindow(start_ms: 4_000, total_ms: 100_000, next_ms: 54_000, reel: reel)
        XCTAssertFalse(page.valid(for: edit, at: 3_999))
        XCTAssertTrue(page.valid(for: edit, at: 4_499))
        XCTAssertFalse(page.valid(for: edit, at: 4_500))
        XCTAssertFalse(StoryWindow(start_ms: 4_000, total_ms: 100_000, next_ms: 56_000, reel: reel)
            .valid(for: edit, at: 4_000))
    }

    func testPortableEditRequiresUnambiguousFieldsAndIndependentPrerequisites() throws {
        let document = """
        {"version":1,"editions":[
          {"work":{"kind":"episode","series_tmdb_id":3917,"season":1,"episode":1},
           "sha256":"\(String(repeating: "a", count: 64))","duration_ms":45000},
          {"work":{"kind":"episode","series_tmdb_id":3917,"season":1,"episode":2},
           "sha256":"\(String(repeating: "b", count: 64))","duration_ms":60000}
        ],"instructions":{"scenes":[
          {"source":0,"start_ms":5000,"end_ms":10500},
          {"source":0,"start_ms":18000,"end_ms":20000},
          {"source":1,"start_ms":9000,"end_ms":14000}
        ],"order":[0,2],"links":[{"trigger":2,"requires":[1],"replay":[0]}]}}
        """
        let edit = try StoryManifest.decode(Data(document.utf8))
        XCTAssertEqual(edit.durationMS, 10_500)
        let escaped = document.replacingOccurrences(of: "version", with: #"vers\u0069on"#)
        XCTAssertEqual(try StoryManifest.decode(Data(escaped.utf8)), edit)
        for (token, invalid) in [
            (#""requires":[1]"#, #""requires":[2]"#),
            (#""trigger":2"#, #""trigger":2,"trigger":2"#),
            (#""version":1"#, #""vers\u0069on":1,"version":1"#),
            (#""end_ms":10500"#, #""end_ms":10500.0"#),
            (#""end_ms":10500"#, #""end_ms":105e2"#),
            ("[0,2]", "[[[[[[[[[0,2]]]]]]]]]"),
        ] {
            let malformed = document.replacingOccurrences(of: token, with: invalid)
            XCTAssertNotEqual(malformed, document)
            XCTAssertThrowsError(try StoryManifest.decode(Data(malformed.utf8)), token)
        }
    }

    func testMarkingAndPortableInstructionsNeverContainAccountFields() throws {
        var draft = StoryDraft(name: "My private name")
        draft.marking = 700
        XCTAssertFalse(draft.append(endingAt: 1_199))
        XCTAssertTrue(draft.append(endingAt: 1_200))
        XCTAssertTrue(draft.append(endingAt: 25_000))
        let callback = try XCTUnwrap(draft.instructions(callback: true))
        XCTAssertEqual(callback.order, [])
        XCTAssertEqual(callback.links?.first?.trigger, 1)
        XCTAssertEqual(callback.links?.first?.replay, [0])
        let edition = StoryManifest.Edition(
            work: .init(kind: .unknown, tmdb_id: nil, series_tmdb_id: nil, season: nil, episode: nil),
            sha256: String(repeating: "a", count: 64), duration_ms: 26_000)
        let manifest = StoryManifest(version: 1, editions: [edition], instructions: callback)
        XCTAssertEqual(manifest.durationMS, 0)
        let cut = StoryManifest(version: 1, editions: [edition], instructions: try XCTUnwrap(draft.instructions(callback: false)))
        XCTAssertEqual(cut.durationMS, 12_500)
        let encoded = try manifest.portableData()
        XCTAssertEqual(try StoryManifest.decode(encoded), manifest)
        let json = String(decoding: encoded, as: UTF8.self)
        XCTAssertFalse(json.contains(draft.name))
        XCTAssertFalse(json.contains("file_id"))
        let withSecret = json.replacingOccurrences(of: "\"kind\":", with: "\"path\":\"private\",\"kind\":")
        XCTAssertThrowsError(try StoryManifest.decode(Data(withSecret.utf8)))
        XCTAssertThrowsError(try StoryManifest.decode(Data(repeating: 32, count: StoryManifest.maxBytes + 1)))
        draft.marking = 100
        XCTAssertTrue(draft.append(endingAt: 900))
        XCTAssertNil(draft.instructions(callback: true))
        draft.marking = 0
        XCTAssertTrue(draft.append(endingAt: 43_200_000))
        XCTAssertNil(draft.instructions(callback: false))
    }

    @MainActor
    func testImportDoesNotSaveOrSubstituteADifferentCut() async throws {
        var draft = StoryDraft()
        XCTAssertTrue(draft.append(endingAt: 1_000))
        let edition = StoryManifest.Edition(
            work: .init(kind: .movie, tmdb_id: 67, series_tmdb_id: nil, season: nil, episode: nil),
            sha256: String(repeating: "f", count: 64), duration_ms: 30_000)
        let manifest = StoryManifest(version: 1, editions: [edition],
                                     instructions: try XCTUnwrap(draft.instructions(callback: false)))
        let source = StorySource(file_id: UUID(), revision: "r1", enabled: true, can_manage: true)
        var requests = 0
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            requests += 1
            XCTAssertEqual(request.path, "api/v1/story/edits/inspect")
            XCTAssertFalse(request.replayAfterRefresh)
            let match = requests == 1
                ? #"{"status":"other_cut"}"#
                : #"{"status":"exact","binding":{"file_id":"\#(source.file_id)","revision":"r1"}}"#
            return NativeResponse(status: 200, body: Data(#"{"status":"success","data":{"sources":[\#(match)]}}"#.utf8))
        })
        do { _ = try await connection.inspect(manifest, source: source); XCTFail() }
        catch StoryImportError.otherCut {}
        let review = try await connection.inspect(manifest, source: source)
        XCTAssertEqual(review.sources.map(\.file_id), [source.file_id])
        XCTAssertEqual(review.manifest, manifest)
        XCTAssertEqual(requests, 2)
    }

    func testAlignRequiresVerifiedCandidatesForEverySceneAndCannotChangeOrder() throws {
        let work = StoryManifest.Work(kind: .episode, tmdb_id: nil, series_tmdb_id: 81, season: 1, episode: 7)
        func manifest(_ digest: String, _ shift: UInt64, order: [UInt16] = [0, 1]) -> StoryManifest {
            let edition = StoryManifest.Edition(work: work, sha256: String(repeating: digest, count: 64),
                                                duration_ms: 80_000)
            return StoryManifest(version: 1, editions: [edition], instructions: .init(scenes: [
                .init(source: 0, start_ms: 500 + shift, end_ms: 2_000 + shift),
                .init(source: 0, start_ms: 5_000 + shift, end_ms: 6_000 + shift),
            ], order: order, links: []))
        }
        let source = manifest("a", 0)
        let target = manifest("b", 250)
        let matches: [StoryProposal.Suggestion] = [
            .init(scene: 0, status: "matched", candidate: .init(start_ms: 750, end_ms: 2_250)),
            .init(scene: 1, status: "matched", candidate: .init(start_ms: 5_250, end_ms: 6_250)),
        ]
        let changes = try StoryProposal(suggestions: matches, revised: target).adjustments(from: source)
        XCTAssertEqual(changes.map(\.before), source.instructions.scenes)
        XCTAssertEqual(changes.map(\.after), target.instructions.scenes)
        for wrong in [manifest("b", 258), manifest("b", 250, order: [1, 0])] {
            XCTAssertThrowsError(try StoryProposal(suggestions: matches, revised: wrong).adjustments(from: source))
        }
        for confidence in ["gap", "ambiguous", "visual_only"] {
            let suspect = StoryProposal.Suggestion(scene: 1, status: confidence, candidate: matches[1].candidate)
            XCTAssertThrowsError(try StoryProposal(suggestions: [matches[0], suspect], revised: target).adjustments(from: source))
        }
    }
}
