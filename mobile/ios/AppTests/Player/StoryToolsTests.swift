import Foundation
import XCTest
@testable import FerrexFoundation
@testable import FerrexClient

@MainActor
final class ExchangeFixture {
    let owner = StoryTestOwner()
    let reel = UUID()
    var enrolled = false
    var supportsTools = true
    var current = true
    var failed = false
    var pending: CheckedContinuation<Void, Never>?
    var delay = false
    var movie: Data?
    var result = #"{"reel":null,"reason":"no_dialogue"}"#
    private(set) var requests = [[String: Any]]()
    private(set) var anchors = [Int]()
    private(set) var reports = 0

    func connection() -> StoryConnection {
        StoryConnection(canManage: false, requireCurrent: {
            if !self.current { throw NativeRequestError.stale }
        }, send: send)
    }

    func follow() async throws -> StoryController {
        let story = StoryController(owner: owner)
        story.follow(file: owner.file, connection: connection())
        try await playerEventually { story.source != nil }
        return story
    }

    func played(_ story: StoryController, from first: UInt64 = 20_321, seconds: Int = 34) {
        for step in 0...seconds {
            let at = first + UInt64(step) * 1_000
            story.observe(file: owner.file, value: .init(positionUS: at * 1_000, durationUS: 120_000_000,
                playing: true, rate: 1, observedAtContinuousUS: at * 1_000))
        }
    }

    private func send(_ request: NativeRequest) async throws -> NativeResponse {
        let support = supportsTools ? #","tools":true"# : ""
        let source = #"{"file_id":"\#(owner.file)","file_revision":"cut","revision":"grant","enabled":\#(enrolled),"can_manage":false\#(support)}"#
        let payload: String
        switch request.path {
        case "api/v1/story/source/\(owner.file.uuidString.lowercased())":
            payload = source
        case "api/v1/story/exchange":
            XCTAssertEqual(request.method, .post)
            XCTAssertFalse(request.replayAfterRefresh)
            guard case .json(let body) = request.body,
                  let json = try JSONSerialization.jsonObject(with: body) as? [String: Any]
            else { throw NativeRequestError.undecodable }
            requests.append(json)
            if delay { await withCheckedContinuation { pending = $0 } }
            if failed { return NativeResponse(status: 503) }
            if let movie {
                payload = #"{"reel":{"id":"\#(reel)","bytes":\#(movie.count),"duration_ms":3000,"clips":1,"moments":[{"until_ms":3000,"source_ms":51000}]}}"#
            } else { payload = result }
        case "api/v1/story/reels/\(reel.uuidString.lowercased())":
            let bytes = try XCTUnwrap(movie)
            let range = try XCTUnwrap(request.headers["Range"])
            let ends = range.dropFirst("bytes=".count).split(separator: "-")
            guard ends.count == 2, let first = Int(ends[0]), let last = Int(ends[1]),
                  first >= 0, first <= last, last < bytes.count else { throw NativeRequestError.invalidPath }
            let window = bytes.subdata(in: first..<(last + 1))
            return NativeResponse(status: 206, headers: [
                "Content-Type": "video/mp4", "Content-Length": String(window.count),
                "Content-Range": "bytes \(first)-\(last)/\(bytes.count)",
            ], body: window)
        case "api/v1/story/anchor":
            XCTAssertEqual(request.method, .post)
            XCTAssertFalse(request.replayAfterRefresh)
            guard case .json(let body) = request.body,
                  let json = try JSONSerialization.jsonObject(with: body) as? [String: Any],
                  let ms = json["position_ms"] as? Int else { throw NativeRequestError.undecodable }
            XCTAssertEqual(json["revision"] as? String, "grant")
            anchors.append(ms)
            payload = #"{"anchor":null}"#
        case "api/v1/story/coverage":
            reports += 1
            payload = source
        default:
            XCTFail("Replay must not call the ordinary player, a history query or settings")
            throw NativeRequestError.invalidPath
        }
        return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
    }
}

@MainActor
final class StoryToolsTests: XCTestCase {
    func testWindowUsesOnlyRealPlaybackAndFreezesOnPause() {
        var clock = StoryExchangeClock()
        func sample(_ ms: UInt64, _ elapsed: UInt64) {
            clock.sample(.init(positionUS: ms * 1_000, clockUS: elapsed * 1_000, rate: 1))
        }
        sample(45_000, 100)
        sample(45_000, 300)
        XCTAssertFalse(clock.ready)
        sample(46_000, 1_100)
        sample(47_000, 2_100)
        clock.observe(nil)
        XCTAssertEqual(clock.window(at: 47_320), 45_000..<47_000)
        XCTAssertNil(clock.window(at: 46_999))
        XCTAssertNil(clock.window(at: 47_751))
        sample(47_100, 2_200)
        XCTAssertFalse(clock.ready)
        sample(48_100, 3_200)
        XCTAssertEqual(clock.window(at: 48_100), 47_100..<48_100)
        sample(89_000, 3_300)
        XCTAssertFalse(clock.ready)
        sample(90_000, 4_300)
        XCTAssertEqual(clock.window(at: 90_000), 89_000..<90_000)
    }

    func testExchangeWhileUnenrolledUsesSelectedLanguagesAndShowsOrdinaryRewind() async throws {
        let data = ExchangeFixture()
        data.owner.captions = "fr_CA"
        data.owner.audio = "pt_BR"
        let story = try await data.follow()
        defer { story.retire() }
        XCTAssertTrue(story.offersExchange)
        XCTAssertFalse(story.replayExchange())
        data.played(story)
        story.markInteraction()
        story.observe(file: data.owner.file, value: nil)
        XCTAssertTrue(story.replayExchange())
        try await playerEventually { !story.busy }
        let query = try XCTUnwrap(data.requests.first)
        XCTAssertEqual(query["from_ms"] as? Int, 24_321)
        XCTAssertEqual(query["position_ms"] as? Int, 54_321)
        XCTAssertEqual(query["language"] as? String, "fr-CA")
        XCTAssertEqual(query["audio_language"] as? String, "pt-BR")
        XCTAssertEqual(query["revision"] as? String, "grant")
        XCTAssertNil(query["query"])
        XCTAssertTrue(story.showing)
        XCTAssertEqual(story.notice, "No complete line here. Try replay just after someone finishes speaking.")
        XCTAssertFalse(story.exchangeRetry)
        XCTAssertNil(story.engine)
        let start = try XCTUnwrap(story.rewindInstead())
        XCTAssertEqual(start, 39.321, accuracy: 0.001)
        XCTAssertNil(story.rewindInstead())
        XCTAssertEqual(data.owner.returned, [true])
        XCTAssertEqual(data.owner.captions, "fr_CA")
        XCTAssertEqual(data.owner.audio, "pt_BR")
        XCTAssertTrue(data.anchors.isEmpty)
        XCTAssertEqual(data.reports, 0)
    }

    func testMissingOrDisallowedSubtitlesExplainTheLimitAndAlwaysOfferRewind() async throws {
        for (reason, phrase) in [("no_text_track", "text subtitle track"),
                                 ("dialogue_disabled", "server doesn’t allow"),
                                 ("subtitle_unavailable", "another subtitle language")] {
            let data = ExchangeFixture()
            data.result = #"{"reel":null,"reason":"\#(reason)"}"#
            let story = try await data.follow()
            defer { story.retire() }
            data.played(story)
            XCTAssertTrue(story.replayExchange())
            try await playerEventually { !story.busy }
            XCTAssertTrue(story.notice?.contains(phrase) == true)
            XCTAssertFalse(story.exchangeRetry)
            XCTAssertNotNil(story.rewindInstead())
            XCTAssertEqual(data.owner.returned, [true])
            XCTAssertEqual(data.requests.count, 1)
        }
    }

    func testOlderServerAndStaleHeldClockDoNotAuthorizeAnyExchange() async throws {
        for older in [true, false] {
            let data = ExchangeFixture()
            data.supportsTools = !older
            let story = try await data.follow()
            defer { story.retire() }
            data.played(story)
            XCTAssertEqual(story.offersExchange, !older)
            data.owner.positionMS = 55_900
            XCTAssertFalse(story.replayExchange())
            XCTAssertFalse(story.showing)
            XCTAssertNil(data.owner.active)
            XCTAssertTrue(data.requests.isEmpty)
        }
    }

    func testOnlyAnEnrolledDeliberateSeekWithAnObservedDestinationAnchors() async throws {
        let data = ExchangeFixture()
        data.enrolled = true
        let story = try await data.follow()
        defer { story.retire() }
        data.played(story, from: 4_000, seconds: 1)
        story.observe(file: data.owner.file, value: nil)
        story.seeking(to: 10, playing: false)
        data.played(story, from: 10_000, seconds: 1)
        story.seeking(to: 20, playing: true)
        XCTAssertFalse(story.exchangeReady)
        data.played(story, from: 60_000, seconds: 1)
        story.seeking(to: 35, playing: true)
        data.played(story, from: 35_200, seconds: 1)
        try await playerEventually { !data.anchors.isEmpty }
        XCTAssertEqual(data.anchors, [35_200])
        // Let playback continue, pause and finally reach the endpoint.
        // None of the decoder traffic, including a late menu completion
        // after stop, is a fresh deliberate input.
        data.played(story, from: 37_200, seconds: 2)
        story.observe(file: data.owner.file, value: nil)
        story.markInteraction()
        await Task.yield()
        data.played(story, from: 119_000, seconds: 1)
        story.markInteraction()
        await Task.yield()
        XCTAssertEqual(data.anchors, [35_200])
    }

    func testRetryKeepsOneHoldAndLateRepliesCannotAffectTheNextVisit() async throws {
        let data = ExchangeFixture()
        data.owner.audio = "de"
        data.failed = true
        let story = try await data.follow()
        defer { story.retire() }
        data.played(story)
        XCTAssertTrue(story.replayExchange())
        try await playerEventually { story.exchangeRetry }
        XCTAssertEqual(data.requests.first?["language"] as? String, "de")
        data.failed = false
        data.delay = true
        story.prepareExchange()
        try await playerEventually { data.pending != nil }
        story.leave()
        data.pending?.resume()
        data.delay = false
        data.result = #"{"reel":null,"reason":"audio_unavailable"}"#
        XCTAssertTrue(story.replayExchange())
        try await playerEventually { !story.busy }
        XCTAssertEqual(story.notice, "This exchange isn’t available in your audio language.")
        XCTAssertEqual(data.requests.count, 3)
        XCTAssertEqual(data.owner.returned, [true])
        story.leave()
        XCTAssertEqual(data.owner.returned, [true, true])
    }

    func testRejectsSplicesAndAnyDurationBeyondTheRequestedWindow() async throws {
        let data = ExchangeFixture()
        let connection = data.connection()
        let source = try await connection.source(data.owner.file)
        for (ms, clips, valid) in [(49_000, 1, true), (49_001, 1, false), (47_000, 2, false), (39_999, 1, false)] {
            data.result = #"{"reel":{"id":"\#(data.reel)","bytes":4000,"duration_ms":1000,"clips":\#(clips),"moments":[{"source_ms":\#(ms),"until_ms":1000}]}}"#
            do {
                let result = try await connection.replayExchange(source, from: 40_000, to: 50_000,
                                                                  captions: nil, audio: nil)
                XCTAssertTrue(valid)
                XCTAssertEqual(result.reel?.id, data.reel)
            } catch {
                XCTAssertFalse(valid)
                XCTAssertEqual(error as? NativeRequestError, .undecodable)
            }
        }
    }
}
