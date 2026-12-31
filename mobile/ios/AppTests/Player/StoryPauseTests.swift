import Foundation
import XCTest
@testable import FerrexFoundation
@testable import FerrexClient

@MainActor
final class StoryPauseFixture {
    let owner = StoryTestOwner()
    var enabled = true
    var supported = true
    var canManage = true
    var current = true
    var response = StoryPauseFixture.quote
    var extended = StoryPauseFixture.added
    var delayCoverage = false
    var failCoverage = false
    var delayLookup = false
    var unavailable = false
    var pending: CheckedContinuation<Void, Never>?
    var contexts = [[String: Any]]()
    var previews = [[String: Any]]()
    var writes = 0
    var reports = 0
    var threadReads = 0
    var movieBytes: Data?
    private let reel = UUID()

    static let quote = #"""
    {"season":1,"episode":3,"dialogue":"available","authored":false,
     "line":{"season":1,"episode":3,"source_ms":52000,"text":"The harbor map is gone"},
     "earlier":{"season":1,"episode":1,"source_ms":86000,"text":"Hide the harbor map under the desk"},
     "can_search":true,"threads":{"phrases":["harbor map"]},"pause_thread":0,"recent_ms":12000,
     "can_include_earlier":true,"includes_earlier":false}
    """#
    static let silent = #"""
    {"dialogue":"no_track","authored":false,"callback":"no_dialogue","thread":"no_dialogue",
     "can_search":false,"threads":{"phrases":[]},"recent_ms":5100,
     "can_include_earlier":false,"includes_earlier":false}
    """#
    static let recurring = #"""
    {"dialogue":"available","authored":false,"callback":"no_recent_line","thread":"no_recent_line",
     "can_search":true,"threads":{"phrases":["copper bell","turnpike"]},"recent_ms":5100,
     "can_include_earlier":false,"includes_earlier":false}
    """#
    static let incomplete = #"""
    {"season":1,"episode":4,"dialogue":"no_track","authored":false,
     "callback":"no_dialogue","thread":"no_recent_line","recap":"no_match",
     "can_search":false,"threads":{"phrases":[]},"recent_ms":0,
     "can_include_earlier":false,"includes_earlier":false,"earlier_unavailable":true}
    """#
    static let missed = #"""
    {"dialogue":"available","authored":false,"callback":"no_match","thread":"no_recent_line",
     "can_search":true,"threads":{"phrases":["the map"]},"suggestions":{"phrases":["the harbor"]},
     "recent_ms":0,"can_include_earlier":false,"includes_earlier":false}
    """#
    static let partial = #"""
    {"season":1,"episode":3,"dialogue":"no_coverage","authored":false,"callback":"no_coverage",
     "thread":"no_coverage","recap":"no_coverage","can_search":false,"threads":{"phrases":[]},
     "recent_ms":0,"can_include_earlier":true,"includes_earlier":false}
    """#
    static let movie = #"""
    {"dialogue":"no_coverage","authored":false,"callback":"no_coverage",
     "thread":"no_coverage","recap":"no_coverage","can_search":false,"threads":{"phrases":[]},
     "recent_ms":0,"can_include_earlier":false,"can_recap_movie":true,"includes_earlier":false}
    """#
    static let added = quote.replacingOccurrences(of: #""includes_earlier":false"#, with: #""includes_earlier":true"#)

    private var source: String {
        let support = supported ? #","pause_context":true"# : ""
        let revision = enabled ? "enrolled" : "off"
        return #"{"file_id":"\#(owner.file)","file_revision":"cut","revision":"\#(revision)","enabled":\#(enabled),"can_manage":\#(canManage)\#(support)}"#
    }

    func release() {
        pending?.resume()
        pending = nil
    }

    func connection() -> StoryConnection {
        StoryConnection(canManage: canManage, requireCurrent: {
            if !self.current { throw NativeRequestError.stale }
        }, send: send)
    }

    func follow(_ store: (any FerrexPreferenceStore)? = nil) async throws -> StoryController {
        let story = StoryController(owner: owner, preferences: store)
        story.follow(file: owner.file, connection: connection())
        try await playerEventually { story.available }
        return story
    }

    private func send(_ request: NativeRequest) async throws -> NativeResponse {
        let payload: String
        switch request.path {
        case "api/v1/story/source/\(owner.file.uuidString.lowercased())":
            payload = source
        case "api/v1/story/settings":
            guard case .json(let data) = request.body,
                  let json = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let setting = json["enabled"] as? Bool else { throw NativeRequestError.invalidPath }
            writes += 1
            enabled = setting
            payload = #"{"enabled":\#(setting)}"#
        case "api/v1/story/coverage":
            reports += 1
            if delayCoverage { await withCheckedContinuation { pending = $0 } }
            if failCoverage { return NativeResponse(status: 503) }
            payload = source
        case "api/v1/story/threads":
            threadReads += 1
            payload = #"{"phrases":["copper bell"]}"#
        case "api/v1/story/context", "api/v1/story/preview":
            guard case .json(let data) = request.body,
                  let json = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw NativeRequestError.invalidPath
            }
            XCTAssertEqual(request.method, .post)
            XCTAssertFalse(request.replayAfterRefresh)
            XCTAssertEqual(json["offset"] as? Int, 0)
            XCTAssertEqual(json["revision"] as? String, "enrolled")
            if request.path == "api/v1/story/context" {
                contexts.append(json)
                XCTAssertEqual(json["mode"] as? String, "callback")
                XCTAssertNil(json["query"])
                if delayLookup { await withCheckedContinuation { pending = $0 } }
                if unavailable { return NativeResponse(status: 503) }
                payload = json["include_earlier"] as? Bool == true ? extended : response
            } else {
                previews.append(json)
                if let movie = movieBytes {
                    payload = #"{"reel":{"id":"\#(reel)","bytes":\#(movie.count),"duration_ms":3000,"clips":1}}"#
                } else {
                    payload = #"{"reel":null,"reason":"no_match"}"#
                }
            }
        case "api/v1/story/reels/\(reel.uuidString.lowercased())":
            let range = try XCTUnwrap(request.headers["Range"])
            let parts = range.dropFirst("bytes=".count).split(separator: "-")
            guard let movie = movieBytes, range.hasPrefix("bytes="), parts.count == 2,
                  let first = Int(parts[0]), let last = Int(parts[1]),
                  first >= 0, last >= first, last < movie.count else { throw NativeRequestError.invalidPath }
            let bytes = movie.subdata(in: first..<(last + 1))
            return NativeResponse(status: 206, headers: [
                "Content-Type": "video/mp4", "Content-Length": "\(bytes.count)",
                "Content-Range": "bytes \(first)-\(last)/\(movie.count)",
            ], body: bytes)
        default:
            XCTFail("Unexpected request")
            throw NativeRequestError.invalidPath
        }
        return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
    }
}

@MainActor
final class StoryPauseTests: XCTestCase {
    private typealias Fixture = StoryPauseFixture

    func testQuotesRequireASafeEarlierClockAndBoundedLiteralText() throws {
        func decode(_ payload: String) throws -> StoryContext {
            try JSONDecoder().decode(StoryContext.self, from: Data(payload.utf8))
        }
        let context = try decode(Fixture.quote)
        XCTAssertTrue(context.valid(at: 54_321, earlier: false))
        XCTAssertFalse(context.valid(at: 52_000, earlier: false))
        let card = try XCTUnwrap(StoryPauseCard.make(context, canManage: true, includeEarlier: false))
        XCTAssertEqual(card.choice, .callback)
        XCTAssertTrue(card.heading.contains("S1 E1"))
        for hint in ["", #""pause_thread":9,"#] {
            let literal = try decode(Fixture.quote.replacingOccurrences(of: #""pause_thread":0,"#, with: hint))
            XCTAssertNil(StoryPauseCard.make(literal, canManage: true, includeEarlier: false))
            XCTAssertNotNil(literal.followPhrase)
        }
        XCTAssertNil(StoryPauseCard.make(context, canManage: true, includeEarlier: true))
        XCTAssertFalse(String(reflecting: context).contains("map"))
        XCTAssertFalse(String(reflecting: card).contains("map"))
        XCTAssertFalse(String(reflecting: context.line).contains("map"))
        for invalid in [
            Fixture.quote.replacingOccurrences(of: #""episode":1"#, with: #""episode":4"#),
            Fixture.quote.replacingOccurrences(of: "Hide the harbor map", with: String(repeating: "x", count: 121)),
            Fixture.quote.replacingOccurrences(of: "Hide the harbor map", with: #"map\u202Ename"#),
            Fixture.quote.replacingOccurrences(of: "12000", with: "12001"),
            Fixture.added
        ] {
            XCTAssertFalse(try decode(invalid).valid(at: 54_321, earlier: false))
        }
    }

    func testCardFollowsOnlyAnExactRelatedPhraseAndRefreshMustAgreeOnTheSameChoice() async throws {
        let server = Fixture()
        server.response = Fixture.quote.replacingOccurrences(
            of: #"["harbor map"]"#, with: #"["maple","harbor map room","harbor map"]"#)
            .replacingOccurrences(of: #""pause_thread":0"#, with: #""pause_thread":2"#)
        let story = try await server.follow()
        defer { story.retire() }
        story.observePause()
        try await playerEventually { story.suggestion != nil }
        let card = try XCTUnwrap(story.suggestion)
        XCTAssertTrue(card.message.isEmpty)
        XCTAssertNil(card.alternate)
        XCTAssertEqual(card.alternateLabel, "Read line")
        story.choose(card, alternate: true)
        let revealed = try XCTUnwrap(story.suggestion)
        XCTAssertNotEqual(revealed.id, card.id)
        XCTAssertTrue(revealed.message.contains("Hide the harbor map"))
        XCTAssertEqual(revealed.alternate, .follow("harbor map"))
        XCTAssertFalse(story.showing)
        XCTAssertEqual(server.contexts.count, 1)
        XCTAssertTrue(server.previews.isEmpty)
        story.choose(card, alternate: true)
        XCTAssertEqual(story.suggestion?.id, revealed.id)
        story.choose(revealed, alternate: true)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        XCTAssertEqual(server.previews.first?["mode"] as? String, "thread")
        XCTAssertEqual(server.previews.first?["query"] as? String, "harbor map")
        story.leave()
        server.owner.positionMS += 1_000
        story.observePause()
        XCTAssertNil(story.suggestion)
        XCTAssertFalse(story.loadingContext)
        let fresh = Fixture()
        let another = try await fresh.follow()
        defer { another.retire() }
        another.observePause()
        try await playerEventually { another.suggestion != nil }
        let next = try XCTUnwrap(another.suggestion)
        another.choose(next, alternate: true)
        let read = try XCTUnwrap(another.suggestion)
        fresh.response = Fixture.missed
        another.choose(read, alternate: true)
        try await playerEventually { another.notice != nil && !another.busy }
        XCTAssertTrue(fresh.previews.isEmpty)
        XCTAssertTrue(another.showing)
    }

    func testQuietSceneKeepsRecurringPhrasesAndRecentReplayInThePanel() async throws {
        let server = Fixture()
        server.response = Fixture.recurring
        let story = try await server.follow()
        defer { story.retire() }
        story.observePause()
        try await playerEventually { story.context != nil }
        XCTAssertNil(story.suggestion)
        XCTAssertNil(server.owner.active)
        let quiet = try XCTUnwrap(story.context)
        XCTAssertEqual(quiet.recurringPhrase, "copper bell")
        XCTAssertEqual(quiet.replayTitle, "Replay last 5 seconds")
        story.present()
        try await playerEventually { story.context != nil && !story.busy }
        story.query = "copper bell"
        story.preview(.thread)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        XCTAssertEqual(server.previews.first?["query"] as? String, "copper bell")
        XCTAssertEqual(server.previews.first?["mode"] as? String, "thread")

        let unmatched = try JSONDecoder().decode(StoryContext.self, from: Data(Fixture.missed.utf8))
        XCTAssertNil(unmatched.recurringPhrase)
        let spoken = Fixture.recurring.replacingOccurrences(of: #""authored":false"#,
            with: #""authored":false,"line":{"source_ms":49000,"text":"Where are we?"}"#)
        let otherLine = try JSONDecoder().decode(StoryContext.self, from: Data(spoken.utf8))
        XCTAssertNil(otherLine.recurringPhrase)
        XCTAssertNil(otherLine.followPhrase)
    }

    func testPartialEarlierFailureLeavesRetryActionsAndPreservesCurrentClockLimits() async throws {
        let server = Fixture()
        server.response = Fixture.incomplete
        let story = try await server.follow()
        defer { story.retire() }
        story.present()
        try await playerEventually { story.context != nil }
        let moment = try XCTUnwrap(story.context)
        XCTAssertTrue(moment.canRetry)
        XCTAssertTrue(moment.guidance(includeEarlier: false).contains("earlier episodes"))
        XCTAssertNotNil(moment.reason(.recent))
        XCTAssertNotNil(moment.reason(.callback))
        XCTAssertNotNil(moment.reason(.thread))
        XCTAssertNil(moment.reason(.thread, query: "bell"))
        XCTAssertNil(moment.browseReason)
        XCTAssertNil(moment.reason(.recap))
        story.preview(.callback)
        XCTAssertEqual(story.notice, moment.reason(.callback))
        XCTAssertTrue(server.previews.isEmpty)
        story.browseThreads()
        try await playerEventually { !story.threads.isEmpty }
        XCTAssertEqual(server.threadReads, 1)
        story.closeThreads()
        story.query = "bell"
        story.preview(.thread)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        XCTAssertEqual(server.previews.first?["query"] as? String, "bell")
        let misses = Fixture.incomplete.replacingOccurrences(of: "no_dialogue", with: "no_match")
            .replacingOccurrences(of: "no_recent_line", with: "no_match")
        let incomplete = try JSONDecoder().decode(StoryContext.self, from: Data(misses.utf8))
        XCTAssertNil(incomplete.reason(.callback))
        XCTAssertNil(incomplete.reason(.thread))
        server.response = Fixture.silent
        story.refresh()
        try await playerEventually { story.context != nil && !story.busy }
        XCTAssertEqual(story.context?.canRetry, false)
        XCTAssertNotNil(story.context?.browseReason)
    }

    func testASettledPauseFlushesCoverageFirstAndNeverAcquiresAHoldOrRepeatsTheRead() async throws {
        let server = Fixture()
        server.owner.captions = "pt_BR"
        server.owner.audio = "en"
        server.delayCoverage = true
        let story = try await server.follow()
        defer { server.release(); story.retire() }
        story.query = "private draft"
        server.owner.settled = false
        story.observePause()
        XCTAssertFalse(story.loadingContext)
        for n in 51...54 {
            let t = UInt64(n) * 1_000_000
            story.observe(file: server.owner.file, value: .init(positionUS: t, durationUS: 120_000_000,
                                                                playing: true, rate: 1, observedAtContinuousUS: t))
        }
        server.owner.settled = true
        story.observePause()
        try await playerEventually { server.pending != nil }
        try await Task.sleep(for: .milliseconds(410))
        XCTAssertTrue(server.contexts.isEmpty)
        server.release()
        try await playerEventually { story.suggestion != nil }
        let body = try XCTUnwrap(server.contexts.first)
        XCTAssertEqual(body["position_ms"] as? Int, 54_321)
        XCTAssertEqual(body["language"] as? String, "pt-BR")
        XCTAssertEqual(body["audio_language"] as? String, "en")
        XCTAssertNil(body["include_earlier"])
        XCTAssertEqual(server.reports, 1)
        XCTAssertNil(server.owner.active)
        XCTAssertTrue(server.previews.isEmpty)
        let card = try XCTUnwrap(story.suggestion)
        XCTAssertTrue(card.message.isEmpty)
        XCTAssertTrue(card.canRead)
        story.dismiss(card)
        story.choose(card, alternate: true)
        XCTAssertNil(story.suggestion)
        story.stopPause()
        story.observePause()
        XCTAssertFalse(story.loadingContext)
        XCTAssertNil(story.suggestion)
        XCTAssertEqual(server.contexts.count, 1)
        XCTAssertFalse(story.showing)
        story.choose(card)
        XCTAssertFalse(story.showing)
    }

    func testAChangedTrackPositionAttemptOrGrantRetiresTheSuggestion() async throws {
        let server = Fixture()
        server.delayLookup = true
        let story = try await server.follow()
        defer { server.release(); story.retire() }
        story.observePause()
        try await playerEventually { server.pending != nil }
        server.owner.attempt = UUID()
        server.delayLookup = false
        server.release()
        await Task.yield()
        XCTAssertNil(story.suggestion)
        story.observePause()
        try await playerEventually { story.suggestion != nil }
        let old = try XCTUnwrap(story.suggestion)
        server.owner.captions = "es"
        story.choose(old)
        XCTAssertFalse(story.showing)
        story.observePause()
        XCTAssertNil(story.suggestion)
        XCTAssertFalse(story.loadingContext)
        let fresh = Fixture()
        let another = try await fresh.follow()
        defer { another.retire() }
        another.observePause()
        try await playerEventually { another.suggestion != nil }
        let next = try XCTUnwrap(another.suggestion)
        fresh.owner.positionMS = 4_000
        another.choose(next)
        XCTAssertFalse(another.showing)
        fresh.current = false
        another.observePause()
        XCTAssertNil(another.suggestion)
        XCTAssertNil(another.context)
        XCTAssertNil(fresh.owner.active)
        XCTAssertTrue(fresh.previews.isEmpty)
        XCTAssertNil(server.owner.active)
        XCTAssertTrue(server.previews.isEmpty)
    }

    func testInvitationRequiresConsentAndDeviceHidingNeverDeletesOrBlocksManualAccess() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let server = Fixture()
        server.enabled = false
        let story = try await server.follow(store)
        defer { story.retire() }
        story.observePause()
        try await playerEventually { story.suggestion != nil }
        let offer = try XCTUnwrap(story.suggestion)
        XCTAssertEqual(offer.choice, .open)
        story.choose(offer)
        try await playerEventually { story.showing && !story.busy }
        XCTAssertEqual(server.writes, 0)
        XCTAssertTrue(server.contexts.isEmpty)
        story.setHidden(true)
        XCTAssertTrue(UserDefaultsPreferenceStore(suiteName: suite).value(SettingsPreferenceKeys.hideStoryOnPause))
        story.setEnabled(true)
        try await playerEventually { story.context != nil }
        XCTAssertEqual(server.writes, 1)
        story.leave()
        story.observePause()
        XCTAssertFalse(story.loadingContext)
        XCTAssertNil(story.suggestion)
        story.present()
        try await playerEventually { story.context != nil }
        XCTAssertTrue(story.showing)
        XCTAssertEqual(server.writes, 1)
        XCTAssertEqual(server.contexts.count, 2)
    }

    func testVerifiedEraseReturnsToTheVideoWithoutASetupInvitation() async throws {
        let server = Fixture()
        let story = try await server.follow()
        defer { story.retire() }
        story.present()
        try await playerEventually { story.context != nil }
        XCTAssertNil(story.eraseReceipt)
        story.setEnabled(false)
        try await playerEventually { story.eraseReceipt != nil }
        XCTAssertEqual(server.writes, 1)
        XCTAssertEqual(story.source?.enabled, false)
        XCTAssertFalse(story.showing)
        XCTAssertNil(server.owner.active)
        server.owner.positionMS += 1_000
        story.observePause()
        XCTAssertFalse(story.canSuggest)
        XCTAssertNil(story.suggestion)
        story.present()
        XCTAssertTrue(story.showing)
        story.leave()
    }

    func testMissingSubtitlesStillOfferRecentAndExplainUnavailableControlsInPlace() async throws {
        let server = Fixture()
        server.response = Fixture.silent
        let story = try await server.follow()
        defer { story.retire() }
        story.observePause()
        try await playerEventually { story.context != nil }
        XCTAssertNil(story.suggestion)
        XCTAssertEqual(story.context?.replayTitle, "Replay last 5 seconds")
        story.present()
        try await playerEventually { story.context != nil && !story.busy }
        story.preview(.recent)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        XCTAssertTrue(story.showing)
        XCTAssertEqual(server.previews.first?["mode"] as? String, "recent")
        XCTAssertNil(server.previews.first?["include_earlier"])
        XCTAssertNil(server.previews.first?["query"])
        let context = try XCTUnwrap(story.context)
        XCTAssertNil(context.reason(.recap))
        XCTAssertNil(context.reason(.recent))
        XCTAssertNotNil(context.browseReason)
        XCTAssertNotNil(context.reason(.thread, query: "name"))
        story.preview(.callback)
        XCTAssertEqual(story.notice, context.reason(.callback))
        XCTAssertTrue(story.notice?.contains("subtitles") == true)
        XCTAssertFalse(story.busy)
        XCTAssertEqual(server.previews.count, 1)
        XCTAssertNotNil(server.owner.active)
        XCTAssertTrue(story.showing)
        story.leave()
        story.observePause()
        XCTAssertFalse(story.loadingContext)
        server.owner.positionMS += 1_000
        story.observePause()
        XCTAssertTrue(story.loadingContext)
    }

    func testUnsentCoverageDoesNotDisableManualControlsBasedOnAnEmptyResponse() async throws {
        let server = Fixture()
        server.response = Fixture.partial
        server.failCoverage = true
        let story = try await server.follow()
        defer { story.retire() }
        for n in 52...54 {
            let t = UInt64(n) * 1_000_000
            story.observe(file: server.owner.file, value: .init(positionUS: t, durationUS: 120_000_000,
                                                                playing: true, rate: 1, observedAtContinuousUS: t))
        }
        story.present()
        try await playerEventually { story.context != nil }
        XCTAssertTrue(story.reportFailed)
        XCTAssertNotNil(story.context?.reason(.recap))
        story.preview(.recap)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        XCTAssertTrue(story.showing)
    }

    func testAudioRefusalKeepsThePanelAndExplainsTheFailedReplay() async throws {
        let server = Fixture()
        server.response = Fixture.silent
        server.movieBytes = Data([1, 2, 3])
        server.owner.allowAudio = false
        let story = try await server.follow()
        defer { story.retire() }
        story.present()
        try await playerEventually { story.context != nil }
        story.preview(.recent)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        XCTAssertTrue(story.showing)
        XCTAssertTrue(story.notice?.contains("Audio") == true)
        XCTAssertNotNil(server.owner.active)
        XCTAssertNil(story.engine)
    }

    func testManualActionCanSupersedeASlowLookupWithoutClosingThePanel() async throws {
        let server = Fixture()
        server.delayLookup = true
        let story = try await server.follow()
        defer { server.release(); story.retire() }
        story.present()
        try await playerEventually { server.pending != nil }
        XCTAssertFalse(story.busy)
        story.preview(.recap)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        let message = try XCTUnwrap(story.notice)
        server.release()
        await Task.yield()
        XCTAssertNil(story.context)
        XCTAssertFalse(story.loadingContext)
        XCTAssertEqual(story.notice, message)
        XCTAssertTrue(story.showing)
    }

    func testTransientFailureIsRetryableAndAChoiceDoesNotEraseTheTypedQuery() async throws {
        let server = Fixture()
        server.response = Fixture.missed
        server.unavailable = true
        let story = try await server.follow()
        defer { story.retire() }
        story.present()
        try await playerEventually { story.contextFailed }
        XCTAssertTrue(story.showing)
        XCTAssertNil(story.context)
        server.unavailable = false
        story.refresh()
        try await playerEventually { story.context != nil }
        let context = try XCTUnwrap(story.context)
        XCTAssertNotNil(context.reason(.thread))
        XCTAssertNil(context.reason(.thread, query: "place"))
        story.query = "place"
        story.preview(.callback)
        XCTAssertEqual(story.threads, ["the harbor"])
        XCTAssertTrue(server.previews.isEmpty)
        story.chooseThread(0)
        try await playerEventually { !story.busy }
        XCTAssertEqual(server.previews.first?["query"] as? String, "the harbor")
        XCTAssertEqual(story.query, "place")
        story.closeThreads()
        story.browseThreads()
        XCTAssertEqual(story.threads, ["the map"])
        XCTAssertEqual(server.previews.count, 1)
    }

    func testOnlyExplicitConfirmationExtendsAVisitAndTheChoiceNeverEntersARoom() async throws {
        let server = Fixture()
        server.response = Fixture.partial
        let story = try await server.follow()
        defer { story.retire() }
        story.observePause()
        try await playerEventually { story.suggestion != nil }
        let invitation = try XCTUnwrap(story.suggestion)
        XCTAssertEqual(invitation.choice, .earlier)
        story.choose(invitation)
        try await playerEventually { story.confirmation != nil }
        let prompt = try XCTUnwrap(story.confirmation)
        XCTAssertTrue(prompt.explanation.contains("six"))
        XCTAssertFalse(story.includeEarlier)
        XCTAssertTrue(server.contexts.allSatisfy { $0["include_earlier"] == nil })
        XCTAssertTrue(server.previews.isEmpty)
        story.cancelConfirmation()
        XCTAssertFalse(story.showing)
        story.confirm(prompt)
        XCTAssertFalse(story.includeEarlier)
        story.present()
        try await playerEventually { story.offerEarlier && !story.busy }
        story.ask(.earlier, recap: true)
        story.confirm(try XCTUnwrap(story.confirmation))
        try await playerEventually { story.context?.includes_earlier == true && !story.busy }
        XCTAssertTrue(story.includeEarlier)
        XCTAssertEqual(server.contexts.last?["include_earlier"] as? Bool, true)
        XCTAssertEqual(server.previews.count, 1)
        XCTAssertEqual(server.previews.first?["mode"] as? String, "recap")
        XCTAssertEqual(server.previews.first?["include_earlier"] as? Bool, true)
        story.preview(.recent)
        try await playerEventually { !story.busy }
        XCTAssertNil(server.previews.last?["include_earlier"])
        story.leave()
        XCTAssertTrue(story.includeEarlier)
        let room = StoryRoom(id: UUID(), revision: 1, clock: UUID(), occurrence: UUID(), file: server.owner.file,
                             positionMS: 54_321, members: [UUID(), UUID()], ready: true)
        story.partyTime = { _ in 1 }
        story.follow(file: server.owner.file, connection: server.connection(), room: room)
        XCTAssertFalse(story.includeEarlier)
        let reads = server.contexts.count
        story.observePause()
        XCTAssertFalse(story.loadingContext)
        story.present()
        try await playerEventually { story.showing && !story.busy }
        story.ask(.earlier)
        XCTAssertNil(story.confirmation)
        XCTAssertNil(story.context)
        XCTAssertEqual(server.contexts.count, reads)
        XCTAssertEqual(server.writes, 0)
    }

    func testDecliningSetupFromDetailsDoesNotAskAgainOnPause() async throws {
        let server = Fixture()
        server.enabled = false
        let story = try await server.follow()
        defer { story.retire() }
        XCTAssertTrue(story.presentCatchUp(file: server.owner.file, at: server.owner.positionMS))
        try await playerEventually { story.showing && !story.busy }
        story.leave()
        server.owner.positionMS += 1_000
        story.observePause()
        XCTAssertFalse(story.canSuggest)
        XCTAssertNil(story.suggestion)
        XCTAssertEqual(server.writes, 0)
        XCTAssertTrue(server.contexts.isEmpty)
        story.present()
        XCTAssertTrue(story.showing)
    }

    func testDetailsWaitsForEnrollmentAndThenAsksSeparatelyAboutEarlierEpisodes() async throws {
        let server = Fixture()
        server.response = Fixture.partial
        server.enabled = false
        let story = try await server.follow()
        defer { story.retire() }
        XCTAssertTrue(story.presentCatchUp(file: server.owner.file, at: server.owner.positionMS))
        try await playerEventually { story.showing && !story.busy }
        XCTAssertEqual(server.writes, 0)
        XCTAssertTrue(server.contexts.isEmpty)
        XCTAssertNil(story.confirmation)
        story.setEnabled(true)
        try await playerEventually { story.confirmation != nil }
        let prompt = try XCTUnwrap(story.confirmation)
        XCTAssertTrue(prompt.recap)
        XCTAssertEqual(prompt.kind, .earlier)
        XCTAssertFalse(story.includeEarlier)
        XCTAssertEqual(server.writes, 1)
        XCTAssertTrue(server.contexts.allSatisfy { $0["include_earlier"] == nil })
        XCTAssertTrue(server.previews.isEmpty)
        story.cancelConfirmation()
        XCTAssertFalse(story.showing)
        story.present()
        try await playerEventually { story.context != nil }
        XCTAssertNil(story.confirmation)
        XCTAssertTrue(server.previews.isEmpty)
    }

    func testMovieConfirmationIsBoundToOneHoldAndCannotBeReusedOrRestoredByDetails() async throws {
        let server = Fixture()
        server.response = Fixture.movie
        let story = try await server.follow()
        defer { story.retire() }
        story.setHidden(true)
        XCTAssertFalse(story.presentCatchUp(file: server.owner.file, at: 5_000))
        XCTAssertTrue(story.presentCatchUp(file: server.owner.file, at: 54_321))
        try await playerEventually { story.offerMovie }
        XCTAssertEqual(story.confirmation?.kind, .movie)
        XCTAssertEqual(story.confirmation?.recap, true)
        XCTAssertEqual(story.confirmation?.title, "Seen through 00:54?")
        XCTAssertEqual(story.confirmation?.action, "Yes, play reminder")
        XCTAssertTrue(story.confirmation?.explanation.contains("skipped") == true)
        XCTAssertEqual(StoryMoment.timestamp(3_661_999), "1:01:01")
        XCTAssertTrue(server.previews.isEmpty)
        story.preview(.movieSoFar)
        XCTAssertTrue(server.previews.isEmpty)
        story.ask(.movie)
        let first = try XCTUnwrap(story.confirmation)
        story.leave()
        story.present()
        try await playerEventually { story.offerMovie }
        story.confirm(first)
        XCTAssertTrue(server.previews.isEmpty)
        story.ask(.movie)
        let second = try XCTUnwrap(story.confirmation)
        story.confirm(second)
        try await playerEventually { server.previews.count == 1 && !story.busy }
        let body = try XCTUnwrap(server.previews.first)
        XCTAssertEqual(body["position_ms"] as? Int, 54_321)
        XCTAssertEqual(body["mode"] as? String, "movie_so_far")
        XCTAssertNil(body["query"])
        XCTAssertNil(body["include_earlier"])
        story.confirm(second)
        story.leave()
        XCTAssertTrue(story.presentCatchUp(file: server.owner.file, at: 54_321))
        try await playerEventually { story.offerMovie }
        XCTAssertEqual(server.previews.count, 1)
        XCTAssertFalse(story.includeEarlier)
        XCTAssertFalse(story.canAddLastReplay)
        XCTAssertEqual(server.writes, 0)
    }

    func testRestrictedSignInBlocksEveryOverrideBeforeSendingIt() async throws {
        let server = Fixture()
        server.canManage = false
        let story = try await server.follow()
        defer { story.retire() }
        let source = try XCTUnwrap(story.source)
        let connection = server.connection()
        do {
            _ = try await connection.context(source, at: 12_000, language: nil, audioLanguage: nil, includeEarlier: true)
            XCTFail()
        } catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }
        do {
            _ = try await connection.threads(source, at: 12_000, language: nil, audioLanguage: nil, includeEarlier: true)
            XCTFail()
        } catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }
        for mode in [StoryMode.movieSoFar, .thread, .recap, .callback] {
            do {
                _ = try await connection.preview(source, at: 12_000, mode: mode, query: "", offset: 0,
                                                 language: nil, audioLanguage: nil, includeEarlier: mode != .movieSoFar)
                XCTFail()
            } catch { XCTAssertEqual(error as? NativeRequestError, .invalidPath) }
        }
        XCTAssertTrue(server.previews.isEmpty)
        XCTAssertTrue(server.contexts.isEmpty)
        story.present()
        try await playerEventually { story.contextFailed }
        XCTAssertFalse(story.offerMovie)
        XCTAssertFalse(story.offerEarlier)
        XCTAssertNil(story.context)
        XCTAssertEqual(server.writes, 0)
    }

    func testOldServerKeepsManualRecapWithoutAmbientRequestsOrAProvisionalScope() async throws {
        let server = Fixture()
        server.supported = false
        let story = try await server.follow()
        defer { story.retire() }
        story.observePause()
        XCTAssertFalse(story.loadingContext)
        XCTAssertFalse(story.canSuggest)
        XCTAssertTrue(story.presentCatchUp(file: server.owner.file, at: 54_321))
        try await playerEventually { server.previews.count == 1 && !story.busy }
        XCTAssertEqual(server.previews.first?["mode"] as? String, "recap")
        XCTAssertNil(server.previews.first?["include_earlier"])
        XCTAssertTrue(server.contexts.isEmpty)
        XCTAssertTrue(story.showing)
    }
}
