import Foundation
import XCTest
@testable import FerrexFoundation
import FerrexRemoteCoreFfi
@testable import FerrexClient

@MainActor
final class StoryPartyServer {
    let owner = StoryTestOwner()
    let id = UUID()
    let clock = UUID()
    let roomID = UUID()
    let occurrence = UUID()
    let members: Set<UUID> = [UUID(), UUID()]
    var now: UInt64? = 9_000_000
    var start: UInt64 = 10_000_000
    var phase = StoryMeeting.Phase.waiting
    var autoStart = true
    var current = true
    var differentClock = false
    var delayJoin = false
    var waiting: CheckedContinuation<Void, Never>?
    var actions = [String]()
    var played = [[String: Int]]()
    var movie = Data([1, 2, 3])

    var source: StorySource { StorySource(file_id: owner.file, revision: "v1", enabled: true, can_manage: true) }
    var room: StoryRoom { snapshot(members) }
    func snapshot(_ roster: Set<UUID>, ready: Bool = true) -> StoryRoom {
        StoryRoom(id: roomID, revision: 5, clock: clock, occurrence: occurrence, file: owner.file,
                  positionMS: 54_300, members: roster, ready: ready)
    }
    func connection() -> StoryConnection {
        StoryConnection(canManage: true, requireCurrent: {
            guard self.current else { throw NativeRequestError.stale }
        }, send: send)
    }
    func present() async throws -> StoryController {
        let story = StoryController(owner: owner)
        story.partyTime = { [weak self] _ in self?.now }
        story.follow(file: owner.file, connection: connection(), room: room)
        try await playerEventually { story.available }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        return story
    }

    private func send(_ request: NativeRequest) async throws -> NativeResponse {
        if request.path == "api/v1/story/coverage" {
            guard case .json(let bytes) = request.body,
                  let json = try JSONSerialization.jsonObject(with: bytes) as? [String: Any],
                  let spans = json["spans"] as? [[String: Int]] else { throw NativeRequestError.invalidPath }
            XCTAssertEqual((json["file_id"] as? String)?.lowercased(), owner.file.uuidString.lowercased())
            XCTAssertEqual(json["revision"] as? String, "v1")
            played.append(contentsOf: spans)
        }
        if request.path.hasPrefix("api/v1/story/source/") || request.path == "api/v1/story/coverage" {
            let body = #"{"status":"success","data":{"file_id":"\#(owner.file)","revision":"v1","enabled":true,"can_manage":true}}"#
            return NativeResponse(status: 200, body: Data(body.utf8))
        }
        if request.path == "api/v1/story/reels/\(id.uuidString.lowercased())" {
            let range = try XCTUnwrap(request.headers["Range"])
            let bounds = range.dropFirst("bytes=".count).split(separator: "-")
            guard range.hasPrefix("bytes="), bounds.count == 2,
                  let first = Int(bounds[0]), let last = Int(bounds[1]),
                  first >= 0, last < movie.count, first <= last, last - first < 512 * 1024 else {
                throw NativeRequestError.invalidPath
            }
            let bytes = movie.subdata(in: first..<(last + 1))
            return NativeResponse(status: 206, headers: [
                "Content-Type": "video/mp4", "Content-Length": "\(bytes.count)",
                "Content-Range": "bytes \(first)-\(last)/\(movie.count)",
            ], body: bytes)
        }
        XCTAssertEqual(request.path, "api/v1/story/together")
        XCTAssertEqual(request.method, .post)
        XCTAssertFalse(request.replayAfterRefresh)
        guard case .json(let payload) = request.body,
              let json = try JSONSerialization.jsonObject(with: payload) as? [String: Any],
              let action = json["action"] as? String else { throw NativeRequestError.invalidPath }
        actions.append(action)
        if action == "join" {
            XCTAssertEqual(Set(json.keys), ["action", "room", "revision", "file_id", "source_revision", "position_ms", "selection"])
            XCTAssertEqual(json["position_ms"] as? Int, 54_321)
            XCTAssertEqual(json["revision"] as? Int, 5)
            XCTAssertEqual(json["source_revision"] as? String, "v1")
            XCTAssertEqual((json["file_id"] as? String)?.lowercased(), owner.file.uuidString.lowercased())
            XCTAssertEqual((json["room"] as? String)?.lowercased(), roomID.uuidString.lowercased())
            if delayJoin { await withCheckedContinuation { waiting = $0 } }
        } else {
            XCTAssertEqual(Set(json.keys), ["action", "id"])
            XCTAssertEqual((json["id"] as? String)?.lowercased(), id.uuidString.lowercased())
            if action == "ready", autoStart { phase = .playing }
        }
        let status = action == "leave" ? StoryMeeting.Phase.ended : phase
        let clockID = differentClock ? UUID() : clock
        var reply: [String: Any] = ["id": id.uuidString, "clock_id": clockID.uuidString, "phase": status.rawValue]
        if status == .loading || status == .playing {
            reply["reel"] = ["id": id.uuidString, "bytes": movie.count, "duration_ms": 3000, "clips": 1] as [String: Any]
        }
        if status == .playing { reply["start_us"] = start }
        let bytes = try JSONSerialization.data(withJSONObject: ["status": "success", "data": reply] as [String: Any])
        return NativeResponse(status: 200, body: bytes)
    }
}

@MainActor
final class StoryTogetherTests: XCTestCase {
    func testOnlyAnInstalledPausedOccurrenceWithReadyMembersCanVote() throws {
        let id = UUID().uuidString
        let occurrence = UUID().uuidString
        let boot = UUID().uuidString
        let file = UUID().uuidString
        let me = UUID().uuidString
        let other = UUID().uuidString
        func room(channel: String? = nil, playing: Bool = false, health: PartyHealth = .ready,
                  duplicate: Bool = false) -> PartySnapshot {
            PartySnapshot(room: id, media: PartyMedia(item: id, file: file, episode: true, title: "Film", durationUs: nil),
                programme: PartyProgramme(occurrence: occurrence, channel: channel, queueRevision: 1, queue: [], blocked: false),
                code: nil, members: [
                    PartyMember(id: me, name: "A", platform: "iOS", health: .bestEffort, host: false, canHost: false, yours: true),
                    PartyMember(id: duplicate ? me : other, name: "B", platform: "TV", health: health, host: true, canHost: true, yours: false)
                ], shared: false, waiting: false,
                timeline: PlaybackTimeline(clockId: boot, anchorUs: 500, positionUs: 54_321_000, ratePpm: playing ? 1_000_000 : 0),
                revision: 6, sequence: 8)
        }
        let ready = try XCTUnwrap(StoryRoom.snapshot(room(), paused: true))
        XCTAssertTrue(ready.ready)
        XCTAssertEqual(ready.positionMS, 54_321)
        XCTAssertFalse(try XCTUnwrap(StoryRoom.snapshot(room(), paused: false)).ready)
        XCTAssertFalse(try XCTUnwrap(StoryRoom.snapshot(room(playing: true), paused: true)).ready)
        XCTAssertFalse(try XCTUnwrap(StoryRoom.snapshot(room(health: .reconnecting), paused: true)).ready)
        XCTAssertNil(StoryRoom.snapshot(room(channel: "Channel"), paused: true))
        XCTAssertNil(StoryRoom.snapshot(room(duplicate: true), paused: true))
    }

    func testSharedPanelNeverSendsSoloOperationsAndBackWithdrawsALateVote() async throws {
        let server = StoryPartyServer()
        server.delayJoin = true
        let story = try await server.present()
        defer { story.retire() }
        XCTAssertFalse(story.canManage)
        story.preview(.callback)
        story.browseThreads()
        story.chooseThread(0)
        story.listEdits()
        story.setEnabled(false)
        story.join(.thread)
        XCTAssertFalse(story.busy)
        XCTAssertTrue(server.actions.isEmpty)
        story.join(.recap)
        try await playerEventually { server.waiting != nil }
        story.leave()
        server.waiting?.resume()
        server.waiting = nil
        try await playerEventually { server.actions == ["join", "leave"] }
        XCTAssertEqual(server.owner.returned, [false])
        XCTAssertNil(story.engine)
    }

    func testFollowerReportsOnlyItsActualDecoderIntervalsAndNeverTheRoomTimeline() async throws {
        let server = StoryPartyServer()
        let story = StoryController(owner: server.owner)
        defer { story.retire() }
        let file = server.owner.file
        let connection = server.connection()
        story.partyTime = { _ in server.now }
        story.follow(file: file, connection: connection, room: server.snapshot(server.members, ready: false))
        try await playerEventually { story.source != nil }
        XCTAssertFalse(story.available)
        func observe(_ seconds: UInt64, _ at: UInt64, fileID: UUID? = nil) {
            let fact = NativeMediaSession.Observation(positionUS: seconds * 1_000_000,
                durationUS: 120_000_000, playing: true, rate: 1, observedAtContinuousUS: at * 1_000_000)
            story.observe(file: fileID ?? file, value: fact)
        }
        observe(1, 0, fileID: UUID())
        observe(40, 1)
        observe(41, 2)
        observe(53, 3)
        observe(54, 4)
        story.follow(file: file, connection: connection, room: server.room)
        try await playerEventually { server.played.count == 2 }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        observe(56, 6)
        observe(57, 7)
        story.leave()
        XCTAssertEqual(server.played, [
            ["start_ms": 40_000, "end_ms": 41_000],
            ["start_ms": 53_000, "end_ms": 54_000],
        ])
    }

    func testRosterChangeLostClockAndNewLoginRetireTheVoteAndNeverResume() async throws {
        for change in 0...2 {
            let server = StoryPartyServer()
            let story = try await server.present()
            story.join(.callback)
            try await playerEventually { server.actions == ["join"] }
            switch change {
            case 0:
                let roster = server.snapshot([UUID(), UUID()])
                story.follow(file: server.owner.file, connection: server.connection(), room: roster)
            case 1: server.now = nil
            default: server.current = false
            }
            try await playerEventually { !story.showing }
            if change != 2 { try await playerEventually { server.actions.last == "leave" } }
            else { XCTAssertEqual(server.actions, ["join"]) }
            XCTAssertEqual(server.owner.returned, [false])
            story.retire()
        }
    }

    func testLoadingVotesTrackBufferingAndOnlyReadyAcceptsTheFirstStart() async throws {
        let server = StoryPartyServer()
        server.phase = .loading
        server.autoStart = false
        let meeting = StoryTogether(server.room, connection: server.connection())
        defer { meeting.end() }
        _ = try await meeting.prepare(source: server.source, position: 54_321, selection: .recap)
        try await meeting.heartbeat(ready: true)
        try await meeting.heartbeat(ready: true)
        try await meeting.heartbeat(ready: false)
        XCTAssertEqual(server.actions, ["join", "ready", "ready", "poll"])
        server.phase = .playing
        do {
            try await meeting.heartbeat(ready: false)
            XCTFail("A withdrawn vote cannot authorize the first start")
        } catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        XCTAssertEqual(meeting.command(serverUS: server.start, actualMS: 0, running: false), .wait)
        try await meeting.heartbeat(ready: true)
        try await meeting.heartbeat(ready: true)
        try await meeting.heartbeat(ready: false)
        XCTAssertEqual(Array(server.actions.suffix(3)), ["ready", "poll", "poll"])
        XCTAssertEqual(meeting.command(serverUS: server.start, actualMS: 0, running: false), .play(start: true, seekMS: nil))
    }

    func testSharedClockRejectsAnEarlyStartClockSwitchAndScheduleRewrite() async throws {
        let server = StoryPartyServer()
        let privateScene = StoryMoment(until_ms: 3_000, source_ms: 1_200, season: 2, episode: 4)
        for moments: [StoryMoment] in [[], [privateScene]] {
            let reel = StoryReel(id: server.id, bytes: 420, duration_ms: 3_000, clips: 1,
                                 next_offset: nil, moments: moments)
            let answer = StoryMeeting(id: server.id, clock_id: server.clock, phase: .loading,
                                      reel: reel, start_us: nil)
            XCTAssertEqual(answer.valid(for: server.room, expected: server.id), moments.isEmpty)
        }
        server.phase = .loading
        let meeting = StoryTogether(server.room, connection: server.connection())
        defer { meeting.end() }
        _ = try await meeting.prepare(source: server.source, position: 54_321, selection: .callback)
        try await meeting.heartbeat(ready: false)
        XCTAssertEqual(server.actions, ["join", "poll"])
        XCTAssertEqual(meeting.command(serverUS: 9_000_000, actualMS: 0, running: true), .stop)
        try await meeting.heartbeat(ready: true)
        XCTAssertEqual(meeting.command(serverUS: 9_000_000, actualMS: 0, running: false), .wait)
        XCTAssertEqual(meeting.command(serverUS: 10_050_000, actualMS: 0, running: false), .play(start: true, seekMS: nil))
        XCTAssertEqual(meeting.command(serverUS: 11_000_000, actualMS: 200, running: true), .play(start: false, seekMS: 1_000))
        XCTAssertEqual(meeting.command(serverUS: 11_100_000, actualMS: 220, running: true), .play(start: false, seekMS: nil))
        XCTAssertEqual(meeting.command(serverUS: 13_000_000, actualMS: 2_800, running: true), .stop)
        server.start += 500
        do { try await meeting.heartbeat(ready: true); XCTFail() }
        catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        server.differentClock = true
        do { try await meeting.heartbeat(ready: true); XCTFail() }
        catch { XCTAssertEqual(error as? NativeRequestError, .undecodable) }
    }
}
