import Foundation
import XCTest
import FerrexFoundation
import FerrexConnectFfi
@testable import FerrexClient

final class LiveSharingTests: XCTestCase {
    func testIndependentPlaylistsCanStayPrivateAndUseTheSameAudienceRevision() throws {
        let library = UUID().uuidString.lowercased(), id = UUID().uuidString.lowercased()
        XCTAssertEqual(try SharingTarget.playlist(library, id, 12).path(),
                       "/api/v1/music/\(library)/playlists/\(id)/visibility")
        XCTAssertThrowsError(try SharingTarget.playlist("../", id, 12).path())
        var draft = SharingDraft(SharingSettings(visibility: .owner, revision: 12, isOwner: true,
                                                canChoose: true, selected: nil, progress: .shared, recordListens: true))
        XCTAssertNil(draft.change)
        draft.recordListens = false
        let change = try XCTUnwrap(draft.change)
        XCTAssertNil(change.progress)
        XCTAssertEqual(change.expectedRevision, 12)
        XCTAssertTrue(change.selected.isEmpty)
        let payload = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(change)) as? [String: Any])
        XCTAssertEqual(payload["record_listens"] as? Bool, false)
        XCTAssertEqual(payload["visibility"] as? String, "private")
        draft.visibility = .everyone
        XCTAssertEqual(draft.change?.progress, .shared)
        XCTAssertEqual(draft.change?.recordListens, false)
    }

    func testChangingOnlyChannelProgressUsesTheAudienceRevision() throws {
        let json = Data(#"{"visibility":"public","revision":12,"is_owner":true,"can_share_with_users":false,"channel_progress":"shared"}"#.utf8)
        var draft = SharingDraft(try JSONDecoder().decode(SharingSettings.self, from: json))
        XCTAssertNil(draft.change)
        draft.progress = .individual
        let change = try XCTUnwrap(draft.change)
        XCTAssertEqual(change.expectedRevision, 12)
        let payload = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(change)) as? [String: Any])
        XCTAssertEqual(payload["channel_progress"] as? String, "individual")
        draft.visibility = .owner
        XCTAssertNil(try XCTUnwrap(draft.change).progress)
    }

    func testPublicPlaylistNeedsAnExplicitMusicAssistantGrant() throws {
        var draft = SharingDraft(SharingSettings(visibility: .owner, revision: 2, isOwner: true,
            canChoose: true, selected: nil, recordListens: true, musicAssistant: false))
        draft.visibility = .everyone
        XCTAssertEqual(draft.change?.musicAssistant, false)
        draft.musicAssistant = true
        let request = try JSONEncoder().encode(XCTUnwrap(draft.change))
        let payload = try XCTUnwrap(JSONSerialization.jsonObject(with: request) as? [String: Any])
        XCTAssertEqual(payload["music_assistant"] as? Bool, true)
        draft.visibility = .owner
        XCTAssertNil(draft.change)
        draft.visibility = .everyone
        XCTAssertEqual(draft.change?.musicAssistant, false)
    }

    func testSelectionIsBoundToPermissionAndReplacedByOtherVisibilities() throws {
        let first = UUID(), second = UUID()
        let users = [SharingPerson(id: first, displayName: "Alex", username: "first"),
                     SharingPerson(id: second, displayName: "Alex", username: "second")]
        var draft = SharingDraft(SharingSettings(visibility: .owner, revision: 3, isOwner: true, canChoose: false, selected: nil))
        draft.visibility = .shared
        draft.people = users
        draft.selected = [first, second]
        XCTAssertFalse(draft.needsPeople)
        XCTAssertNil(draft.change)
        draft = SharingDraft(SharingSettings(visibility: .owner, revision: 3, isOwner: true, canChoose: true, selected: nil))
        draft.visibility = .shared
        XCTAssertTrue(draft.needsPeople)
        draft.people = users
        XCTAssertNil(draft.change)
        draft.selected = [first, second]
        let change = try XCTUnwrap(draft.change)
        XCTAssertEqual(Set(change.selected), [first, second])
        XCTAssertEqual(change.expectedRevision, 3)
        draft.visibility = .everyone
        XCTAssertEqual(draft.change?.selected, [])
        draft.visibility = .owner
        XCTAssertNil(draft.change)
    }

    func testChannelAccessWorksWithBothDefinitionShapesAndEarlierServers() throws {
        let group = Data(#"{"status":"success","data":[{"kind":"personal","definition":{"id":"a","access":{"visibility":"shared","is_owner":false,"channel_progress":"shared","shared_bookmark":{"title":"The pilot","position_ms":32000}}}}]}"#.utf8)
        let programme = try XCTUnwrap(SharingAccess.channels(group)["a"])
        XCTAssertEqual(programme.progress, .shared)
        XCTAssertEqual(programme.bookmark?.title, "The pilot")
        XCTAssertEqual(programme.bookmark?.position, 32_000)
        let response = Data(#"{"status":"success","data":[{"kind":"personal","definition":{"id":"a","access":{"visibility":"shared","is_owner":false}}},{"id":"b","access":{"visibility":"public","is_owner":true}},{"id":"c"}]}"#.utf8)
        let access = try SharingAccess.channels(response)
        XCTAssertEqual(access["a"]?.isOwner, false)
        XCTAssertEqual(access["a"]?.visibility, .shared)
        XCTAssertEqual(access["b"]?.visibility, .everyone)
        XCTAssertNil(access["c"])
        XCTAssertThrowsError(try SharingTarget.channel("a/b").path())
    }

    @MainActor
    func testSharingReadsAndWritesStayOnOneVisitAndNeverReplayAWritingRequest() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let id = LibraryFixtures.id(0xb1)
        let other = LibraryFixtures.id(0x32)
        let settings = "api/v1/collections/\(id)/visibility"
        let recipients = "api/v1/sharing/users"
        let channel = "api/v1/channels/\(id)/visibility"
        func answer(_ value: Any) throws -> NativeResponse {
            NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": value]))
        }
        fixture.json.answer(settings, try answer(["visibility": "private", "revision": 8,
                                                   "can_share_with_users": true, "is_owner": true]))
        fixture.json.answer(recipients, try answer([["id": other, "display_name": "Alex", "username": "alex"]]),
                            NativeResponse(status: 403))
        fixture.json.answer(channel, try answer(["visibility": "shared", "revision": 9, "shared_user_ids": [other],
                                                 "can_share_with_users": true, "is_owner": true]))
        let loaded = try await features.visibility(.collection(id), in: session)
        XCTAssertTrue(loaded.canChoose)
        XCTAssertEqual(fixture.json.paths(), [settings])
        let people = try await features.sharingPeople(in: session)
        let selected = try XCTUnwrap(people.first?.id)
        let change = SharingChange(visibility: .shared, expectedRevision: 8, selected: [selected])
        let saved = try await features.visibility(.channel(id), in: session, change: change)
        XCTAssertEqual(saved.selected, [selected])
        let sent = try XCTUnwrap(fixture.json.requests.last)
        XCTAssertEqual(sent.method, .put)
        XCTAssertFalse(sent.replayAfterRefresh)
        guard case .json(let bytes) = sent.body else { return XCTFail("Missing audience") }
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        XCTAssertEqual(body["expected_revision"] as? Int, 8)
        XCTAssertEqual(body["visibility"] as? String, "shared")
        XCTAssertEqual((body["shared_user_ids"] as? [String])?.map { $0.lowercased() }, [other])
        do {
            _ = try await features.sharingPeople(in: session)
            XCTFail("A permission refusal must hide the directory")
        } catch SharingError.forbidden {}
        XCTAssertFalse(fixture.json.requests.contains { $0.evidence.contains(.accessRefusal) })
        fixture.data.follow(.ready(CorpusSession.identity(policy: 8, permitted: [CorpusSession.movies])))
        do {
            _ = try await features.visibility(.channel(id), in: session, change: change)
            XCTFail("An old editor cannot write under a fresh grant")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(fixture.json.paths(), [settings, recipients, channel, recipients])
    }

    @MainActor
    func testPlaybackOnlySessionsCannotRequestAccountNames() async throws {
        let fixture = CorpusDataFixture()
        let owner = CorpusSession.identity()
        let limited = NativeSessionIdentity(authority: owner.authority, access: owner.access, deviceID: owner.deviceID,
                                            deviceSessionID: owner.deviceSessionID, scope: .playback)
        await fixture.ready(limited)
        let session = try XCTUnwrap(fixture.data.features.session)
        do {
            _ = try await fixture.data.features.sharingPeople(in: session)
            XCTFail("A playback login cannot select recipients")
        } catch FeatureRequestError.Unsupported {}
        XCTAssertTrue(fixture.json.paths().isEmpty)
    }
}
