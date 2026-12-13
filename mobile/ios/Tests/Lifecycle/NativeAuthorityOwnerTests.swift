#if os(iOS)
import AVFoundation
import Foundation
import FerrexConnectFfi
import XCTest
@testable import FerrexFoundation

/// Controlled response tests drive the production composition and real Rust
/// lifecycle. They make no decoded-playback or real-server transport claim.
@MainActor
final class NativeAuthorityOwnerTests: XCTestCase {
    func testDelayedLoginCannotPublishAfterServerSwitchAndRecoveryKeepsIdentity() async throws {
        let fixture = AuthorityConnectionFixture()
        let owner = makeOwner(fixture)
        defer { fixture.completeLogin(); owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        let stableIdentity = owner.deviceID
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        try await owner.browse()
        XCTAssertEqual(owner.items.map(\.title), ["alice movie"])
        fixture.delayLogin = true
        let late = Task { try await owner.login(username: "bob", password: "fixture") }
        try await eventually { fixture.loginGate != nil }
        XCTAssertFalse(owner.canBrowse)
        XCTAssertTrue(owner.items.isEmpty)
        try await owner.connect(input: "https://two.example")
        fixture.completeLogin()
        do { try await late.value; XCTFail("old login became current") } catch {}
        XCTAssertFalse(owner.canBrowse)
        fixture.delayLogin = false
        try await owner.login(username: "bob", password: "fixture")
        try await eventually { owner.canBrowse }
        try await owner.browse()
        XCTAssertEqual(owner.items.map(\.title), ["bob movie"])
        try await owner.connect(input: "https://one.example")
        XCTAssertEqual(owner.deviceID, stableIdentity)
    }

    func testLateLogoutCannotRetireNewAccountOrSendItsOldCredentialToNewServer() async throws {
        let fixture = AuthorityConnectionFixture()
        let owner = makeOwner(fixture)
        defer { fixture.completeLogout(); owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        fixture.delayLogout = true
        let logout = Task { try await owner.logout() }
        try await eventually { fixture.logoutGate != nil }
        XCTAssertFalse(owner.canBrowse)
        try await owner.connect(input: "https://two.example")
        try await owner.login(username: "bob", password: "fixture")
        try await eventually { owner.canBrowse }
        fixture.completeLogout()
        do { try await logout.value; XCTFail("old logout ignored new operation fence") } catch {}
        XCTAssertTrue(owner.canBrowse)
        XCTAssertFalse(fixture.requests.contains { $0.host == "two.example" && $0.authorization == "Bearer access-alice" })
        try await owner.browse()
        XCTAssertEqual(owner.items.map(\.title), ["bob movie"])
    }

    func testLateTokenRotationCannotResurrectOldAccountAfterServerSwitch() async throws {
        let fixture = AuthorityConnectionFixture()
        let owner = makeOwner(fixture)
        defer { fixture.completeRefresh(); owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        fixture.rejectNextBrowse = true
        fixture.delayRefresh = true
        do { try await owner.browse(); XCTFail("rejected token kept catalog authority") } catch {}
        try await eventually { fixture.refreshGate != nil }
        XCTAssertFalse(owner.canBrowse)
        XCTAssertTrue(owner.items.isEmpty)
        try await owner.connect(input: "https://two.example")
        try await owner.login(username: "bob", password: "fixture")
        try await eventually { owner.canBrowse }
        fixture.completeRefresh()
        for _ in 0..<10 { await Task.yield() }
        XCTAssertTrue(owner.canBrowse)
        try await owner.browse()
        XCTAssertEqual(owner.items.map(\.title), ["bob movie"])
        XCTAssertFalse(fixture.requests.contains { $0.host == "two.example" && $0.authorization == "Bearer access-alice" })
    }

    func testStorageRecoveryDoesNotRotateIdentityOrRestoreUnverifiedAccess() async throws {
        let fixture = AuthorityConnectionFixture()
        let store = MemorySecretStore()
        let owner = makeOwner(fixture, store: store)
        defer { owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        let original = owner.deviceID
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        store.fail(.unavailable(-25308))
        do { try await owner.connect(input: "https://one.example"); XCTFail("locked storage admitted recovery") } catch {}
        XCTAssertFalse(owner.canBrowse)
        XCTAssertTrue(owner.items.isEmpty)
        store.fail(nil)
        fixture.rejectNonce = true
        try await owner.connect(input: "https://one.example")
        XCTAssertEqual(owner.deviceID, original)
        try await eventually { fixture.accessRequests >= 2 }
        for _ in 0..<5 { await Task.yield() }
        XCTAssertFalse(owner.canBrowse)
        do { try await owner.browse(); XCTFail("unverified restored credentials exposed catalog") } catch {}
    }

    func testExpiredRestoredSessionRefreshesBeforeRecoveringBrowseAndIdentity() async throws {
        let fixture = AuthorityConnectionFixture()
        let owner = makeOwner(fixture)
        defer { owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        let original = owner.deviceID
        fixture.rejectRestoredValidation = true
        try await owner.connect(input: "https://one.example")
        try await eventually { owner.canBrowse }
        XCTAssertEqual(fixture.refreshRequests, 1)
        XCTAssertEqual(owner.deviceID, original)
        try await owner.browse()
        XCTAssertEqual(owner.items.map(\.title), ["alice movie"])
    }

    func testLateAccessVerificationCannotReauthorizeAfterOwnerRevocation() async throws {
        let fixture = AuthorityConnectionFixture()
        fixture.delayAccess = true
        let owner = makeOwner(fixture)
        defer { fixture.completeAccess(); owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { fixture.accessGate != nil }
        owner.revoke() // same owner entry used by native media events and cutoff
        XCTAssertNil(fixture.profile)
        fixture.completeAccess() // intentionally ignores Task cancellation
        for _ in 0..<10 { await Task.yield() }
        XCTAssertFalse(owner.canBrowse)
        XCTAssertTrue(owner.items.isEmpty)
        do { try await owner.browse(); XCTFail("late access result recreated native authority") } catch {}
    }

    func testRevokingOwnerFencesPendingChosenMediaTicketBeforeItCanInstallAnItem() async throws {
        let fixture = AuthorityConnectionFixture()
        let owner = makeOwner(fixture)
        defer { fixture.completeTicket(); owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        try await owner.browse()
        let chosen = try XCTUnwrap(owner.items.first)
        let acquisition = Task { try await owner.play(chosen) }
        try await eventually { fixture.ticketGate != nil }
        owner.revoke()
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNil(fixture.profile)
        XCTAssertFalse(owner.canBrowse)
        fixture.completeTicket() // server completion deliberately ignores cancellation
        do { try await acquisition.value; XCTFail("late chosen-media acquisition survived revoke") } catch {}
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNil(owner.observation)
        XCTAssertFalse(owner.canBrowse)
    }

    func testLockedStorageDuringLogoutStillRevokesCapturedServerLogin() async throws {
        let fixture = AuthorityConnectionFixture()
        let store = MemorySecretStore()
        let owner = makeOwner(fixture, store: store)
        defer { store.fail(nil); owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        store.fail(.unavailable(-25308))
        do { try await owner.logout(); XCTFail("durable logout failure was hidden") } catch {}
        XCTAssertFalse(owner.canBrowse)
        XCTAssertNil(fixture.profile)
        XCTAssertTrue(fixture.requests.contains {
            $0.path == "api/v1/auth/logout" && $0.host == "one.example" && $0.authorization == "Bearer access-alice"
        })
    }

    func testAForeignPlaybackFileRetiresThePreviousBrowse() async throws {
        let fixture = AuthorityConnectionFixture()
        let owner = makeOwner(fixture)
        defer { owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        try await owner.browse()
        XCTAssertEqual(owner.items.count, 1)
        let previous = try XCTUnwrap(owner.items.first)
        try await owner.browse()
        do {
            try await owner.play(previous)
            XCTFail("A previous browse result was used after an intervening refresh")
        } catch PlaybackTransportError.staleAuthority {}
        fixture.wrongFileOwner = true
        do { try await owner.browse(); XCTFail("Accepted a file owned by a different movie") } catch {}
        XCTAssertFalse(owner.canBrowse)
        XCTAssertTrue(owner.items.isEmpty)
    }

    func testHydrationResponseCannotExposeAnotherAccountsReferences() async throws {
        let fixture = AuthorityConnectionFixture()
        let owner = makeOwner(fixture)
        defer { owner.stop() }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.canBrowse }
        fixture.wrongHydrationAccount = true
        do { try await owner.browse(); XCTFail("foreign authority envelope exposed references") } catch {}
        XCTAssertFalse(owner.canBrowse)
        XCTAssertTrue(owner.items.isEmpty)
    }

    private func makeOwner(_ connection: AuthorityConnectionFixture, store: MemorySecretStore = MemorySecretStore()) -> NativeAuthorityOwner {
        NativeAuthorityOwner(store: store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: connection, platformEvents: false)
    }
    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<250 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled authority transition did not complete")
        throw PlaybackTransportError.staleAuthority
    }
}

/// Small server-shaped MovieReference for the lifecycle and transport
/// fixtures. Include both file identities so playback must match the movie.
func nativeMovieFixture(_ id: String, in library: String, title: String, filename: String,
                        fileOwner: String? = nil) -> [String: Any] {
    let timestamp = "2026-05-01T12:00:00Z"
    let file: [String: Any] = [
        "id": id, "media_id": ["Movie": fileOwner ?? id], "library_id": library,
        "filename": filename, "path": "/fixture/" + filename, "size": 100,
        "discovered_at": timestamp, "created_at": timestamp,
    ]
    let details: [String: Any] = [
        "id": 700, "title": title, "cast": [], "crew": [], "external_ids": [String: String](),
        "images": ["posters": [], "backdrops": [], "logos": [], "stills": []],
    ]
    return ["id": id, "library_id": library, "title": title, "tmdb_id": 700, "details": details,
            "endpoint": "/movies/" + id, "file": file]
}

@MainActor
private final class AuthorityConnectionFixture: NativeConnectionPort {
    struct Request { let host: String?; let path: String; let authorization: String? }
    private let route = DirectConnectionHost()
    var profile: ConnectionProfile? { route.profile }
    var beforeInvalidate: (@MainActor () -> Void)? {
        get { route.beforeInvalidate }
        set { route.beforeInvalidate = newValue }
    }
    var requests: [Request] = []
    var delayLogin = false
    var delayLogout = false
    var delayRefresh = false
    var delayAccess = false
    var rejectNextBrowse = false
    var rejectRestoredValidation = false
    var refreshRequests = 0
    var rejectNonce = false
    var wrongHydrationAccount = false
    var wrongFileOwner = false
    var accessRequests = 0
    var loginGate: CheckedContinuation<Void, Never>?
    var logoutGate: CheckedContinuation<Void, Never>?
    var refreshGate: CheckedContinuation<Void, Never>?
    var accessGate: CheckedContinuation<Void, Never>?
    var ticketGate: CheckedContinuation<Void, Never>?
    func completeLogin() { loginGate?.resume(); loginGate = nil }
    func completeLogout() { logoutGate?.resume(); logoutGate = nil }
    func completeRefresh() { refreshGate?.resume(); refreshGate = nil }
    func completeAccess() { accessGate?.resume(); accessGate = nil }
    func completeTicket() { ticketGate?.resume(); ticketGate = nil }
    func invalidate() { route.invalidate() }
    func connect(input: String) async throws -> ConnectionProfile { try await route.connect(input: input) }
    func mediaEndpoint(mediaID: UUID, lifetime: NativeResourceLifetime) throws -> NativeMediaEndpoint {
        try route.mediaEndpoint(mediaID: mediaID, lifetime: lifetime)
    }
    func request(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?) async throws -> (Data, Int) {
        let host = profile.flatMap { URL(string: $0.savedEndpoint)?.host }
        requests.append(Request(host: host, path: path, authorization: headers["Authorization"]))
        if path != "api/v1/auth/device/login", path != "api/v1/auth/refresh", path != "api/v1/setup/status",
           headers["Authorization"] != "Bearer access-alice", headers["Authorization"] != "Bearer access-bob" {
            return (Data(), 401)
        }
        let username = headers["Authorization"] == "Bearer access-bob" ? "bob" : "alice"
        let account = username == "bob" ? "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb" : "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        if path == "api/v1/stream/\(account)/ticket" {
            await withCheckedContinuation { ticketGate = $0 }
            return (try json(["status": "success", "data": [
                "access_token": "fp1.\(account).\(UUID().uuidString.lowercased()).\(String(repeating: "a", count: 43))",
                "expires_in": 300, "transport": "cookie_v1", "cookie_name": "ferrex_playback_v1"]]), 200)
        }
        switch path {
        case "api/v1/auth/device/login":
            let request = try JSONSerialization.jsonObject(with: body!) as! [String: Any]
            let username = request["username"] as! String
            if delayLogin { await withCheckedContinuation { loginGate = $0 } }
            return (try credential(username), 200)
        case "api/v1/auth/refresh":
            refreshRequests += 1
            if delayRefresh { await withCheckedContinuation { refreshGate = $0 } }
            rejectRestoredValidation = false
            return (try credential("alice"), 200)
        case "api/v1/auth/logout":
            if delayLogout { await withCheckedContinuation { logoutGate = $0 } }
            return (Data(), 204)
        case "api/v1/setup/status": return (try json(["status": "success", "data": [:]]), 200)
        case "api/v1/users/me":
            if rejectRestoredValidation { return (Data(), 401) }
            return (try json(["status": "success", "data": ["id": account]]), 200)
        case "api/v1/users/me/content-access":
            accessRequests += 1
            if delayAccess { await withCheckedContinuation { accessGate = $0 } }
            let formatter = ISO8601DateFormatter()
            let now = Date()
            return (try json(["status": "success", "data": [
                "account_id": account, "server_id": "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
                "policy_revision": 1, "corpus_revision": 1,
                "permitted_library_ids": ["dddddddd-dddd-4ddd-8ddd-dddddddddddd"],
                "verified_at": formatter.string(from: now.addingTimeInterval(-1)),
                "expires_at": formatter.string(from: now.addingTimeInterval(120))],
                "lease": ["version": 2, "request_nonce": rejectNonce ? "wrong" : headers["x-ferrex-verification-nonce"]!,
                          "server_now": formatter.string(from: now)]]), 200)
        case "api/v1/media/query":
            if rejectNextBrowse { rejectNextBrowse = false; return (Data(), 401) }
            return (try json(["status": "success", "data": [["id": ["Movie": account]]]]), 200)
        case "api/v1/media/references:resolve":
            let request = try JSONSerialization.jsonObject(with: body!) as! [String: Any]
            var scope = request["expected"] as! [String: Any]
            if wrongHydrationAccount { scope["account_id"] = "wrong-account" }
            let library = "dddddddd-dddd-4ddd-8ddd-dddddddddddd"
            let movie = nativeMovieFixture(account, in: library, title: "\(username) movie", filename: "movie.mp4",
                                            fileOwner: wrongFileOwner ? "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee" : nil)
            return (try json(["status": "success", "data": ["schema_version": 1,
                "request_id": request["request_id"]!, "authority": scope,
                "items": [["media_id": ["Movie": account], "library_id": library, "reference": ["Movie": movie]]]]]), 200)
        default: return (Data(), 404)
        }
    }
    private func json(_ value: [String: Any]) throws -> Data { try JSONSerialization.data(withJSONObject: value) }
    /// The server's JSON device login and refresh answer.
    private func credential(_ username: String) throws -> Data {
        let account = username == "bob" ? "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb" : "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        return try json(["status": "success", "data": [
            "access_token": "access-\(username)", "refresh_token": "refresh-\(username)", "expires_in": 300,
            "session_id": account, "device_session_id": account, "user_id": account, "scope": "full"]])
    }
}
#endif
