#if os(iOS)
import AVFoundation
import Foundation
import FerrexConnectFfi
import FerrexPresentationCore
import XCTest
@testable import FerrexFoundation

/// A network path update, an unanswered request or a failed stream is not a
/// loss of authority: the production owner and the real Rust lifecycle keep
/// the session, its route and native permits, report outages to the lifecycle
/// and recover by themselves. Controlled answers; the only socket is a refused
/// loopback media address. No real server, bridge or device.
@MainActor
final class NativeConnectivityHintTests: XCTestCase {
    func testPathChangesKeepTheReadySessionRouteAndPermits() async throws {
        let fixture = HintConnection()
        fixture.direct = true
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let lease = try XCTUnwrap(owner.lifetime)
        let sent = fixture.api.lifecycle.count
        let invalidations = fixture.invalidations
        owner.networkChanged(.unavailable)
        XCTAssertEqual(owner.session.state.identity, identity, "an unusable path replaced a live session's state")
        owner.networkChanged(.changed)
        owner.networkChanged(.localNetworkDenied)
        owner.networkChanged(.changed)
        try await settle()
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
        XCTAssertTrue(owner.lifetime === lease, "native permits were withdrawn")
        XCTAssertTrue(owner.canBrowse)
        XCTAssertNotNil(fixture.profile, "the route was retired")
        XCTAssertEqual(fixture.networkHints, 2)
        XCTAssertEqual(fixture.connects, 1)
        XCTAssertEqual(fixture.invalidations, invalidations)
        let resent = fixture.api.lifecycle.dropFirst(sent).map(\.path)
        XCTAssertFalse(resent.contains(NativeDeviceLogin.path), "a path change signed in again")
        XCTAssertFalse(resent.contains("api/v1/users/me"), "a path change validated the session again")
        let response = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(response.status, 200)
    }

    func testUnusablePathIsTypedWithoutALifecycleAndItsReturnReconnects() async throws {
        let fixture = HintConnection()
        let fresh = try started(fixture)
        fresh.networkChanged(.unavailable)
        XCTAssertEqual(fresh.session.state, .failed(.networkUnavailable))
        fresh.networkChanged(.localNetworkDenied)
        XCTAssertEqual(fresh.session.state, .failed(.localNetworkDenied))
        fresh.networkChanged(.changed)
        XCTAssertEqual(fresh.session.state, .noServer(nil), "nothing to reconnect to")
        fresh.stop()

        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        owner.revoke() // no lifecycle runs; the server and its session are remembered
        let server = try XCTUnwrap(owner.session.state.server)
        XCTAssertEqual(owner.session.state, .idle(server: server))
        owner.networkChanged(.unavailable)
        XCTAssertEqual(owner.session.state, .failed(.networkUnavailable))
        XCTAssertTrue(NativeSessionFailure.networkUnavailable.recoversAutomatically)
        owner.networkChanged(.changed)
        try await eventually { owner.session.state.identity?.account == SessionAPIFixture.account("alice") }
        XCTAssertEqual(fixture.connects, 2)
        XCTAssertEqual(fixture.reconnects, 1)
    }

    func testOnlyRememberedDialsUseTheReconnectLabel() async throws {
        let fixture = HintConnection()
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        XCTAssertEqual(fixture.connects, 1)
        XCTAssertEqual(fixture.reconnects, 0)
        try await owner.reconnect()
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
        XCTAssertEqual(fixture.connects, 2)
        XCTAssertEqual(fixture.reconnects, 1)
        try await owner.logout()
        XCTAssertEqual(fixture.connects, 3)
        XCTAssertEqual(fixture.reconnects, 2)
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
        XCTAssertEqual(fixture.connects, 4)
        XCTAssertEqual(fixture.reconnects, 3)
    }

    func testUnansweredVerificationIsAnOutageTheLifecycleRetriesWithoutTeardown() async throws {
        let fixture = HintConnection()
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let authority = try XCTUnwrap(owner.session.state.identity?.authority)
        let lease = try XCTUnwrap(owner.lifetime)
        fixture.unanswered["api/v1/users/me/content-access"] = 1
        owner.driver?.send(.accessStale(epoch: authority.epoch)) // verify again at once
        try await eventually {
            if case .failed(.unavailable(_, .unreachable, true, _)) = owner.session.state { return true }
            return false
        }
        XCTAssertTrue(owner.lifetime === lease, "an outage on a current grant withdrew native permits")
        XCTAssertTrue(owner.canBrowse)
        // Rust backs off and checks again by itself; nothing reconnects.
        try await eventually { owner.session.state.identity?.authority == authority }
        XCTAssertTrue(owner.lifetime === lease)
        XCTAssertEqual(fixture.connects, 1)
        XCTAssertNotNil(fixture.profile)
    }

    func testUnansweredBrowseReportsReachabilityAndKeepsNativePermits() async throws {
        let fixture = HintConnection()
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let lease = try XCTUnwrap(owner.lifetime)
        let probes = fixture.api.count("api/v1/setup/status")
        fixture.unanswered["api/v1/media/query"] = 1
        do { try await owner.browse(); XCTFail("an unanswered browse succeeded") } catch {}
        XCTAssertTrue(owner.lifetime === lease, "no answer is not evidence against the session")
        XCTAssertTrue(owner.canBrowse)
        try await eventually { fixture.api.count("api/v1/setup/status") > probes } // the lifecycle checked the server
        try await owner.browse()
        XCTAssertEqual(owner.items.map(\.title), ["Fixture movie"])
    }

    func testOversizeMovieReferenceDoesNotReportAnOutage() async throws {
        let fixture = HintConnection()
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        try await owner.browse()
        let item = try XCTUnwrap(owner.items.first)
        let access = try XCTUnwrap(owner.session.state.identity?.access)
        let grant = FeatureGrant(accountId: access.accountId, serverId: access.serverId,
                                 policyRevision: access.policyRevision, corpusRevision: access.corpusRevision,
                                 permittedLibraries: access.permittedLibraryIds)
        let key = ContentId(kind: .movie, mediaId: item.movie.uuidString.lowercased())
        let batch = try ReferenceRequestHandle(grant: grant, requestId: UUID().uuidString.lowercased(), items: [key])
        var request = try batch.request().native(content: true)
        request.maximumResponseBytes = 32
        let probes = fixture.api.count("api/v1/setup/status")
        do { _ = try await owner.send(request); XCTFail("Oversize reference was accepted") }
        catch { XCTAssertEqual(error as? NativeRequestError, .tooLarge) }
        try await settle()
        XCTAssertEqual(fixture.api.count("api/v1/setup/status"), probes)
        XCTAssertEqual(owner.items.map(\.id), [item.id])
    }

    func testStreamFailureReleasesTheItemAloneAndKeepsTheSession() async throws {
        let fixture = HintConnection()
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let lease = try XCTUnwrap(owner.lifetime)
        try await owner.browse()
        let item = try XCTUnwrap(owner.items.first)
        // Nothing answers at the media address, however often it is asked. No
        // byte was read, so nothing says the file is unplayable: it is a lost
        // stream, which Retry may recover.
        do {
            try await owner.play(item)
            XCTFail("nothing can have been read")
        } catch { XCTAssertEqual(error as? PlaybackTransportError, .ticketUnavailable) }
        XCTAssertEqual(owner.playback.phase, .stopped(.streamFailed))
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNil(owner.observation)
        XCTAssertEqual(owner.session.state.identity, identity)
        XCTAssertTrue(owner.lifetime === lease)
        XCTAssertTrue(owner.canBrowse)
        XCTAssertNotNil(fixture.profile)
        XCTAssertEqual(owner.items.map(\.id), [item.id], "the catalog stayed available")
        // Authority loss still ends everything, and clears the stop reason.
        try await owner.logout()
        XCTAssertNil(owner.playbackStop)
        XCTAssertFalse(owner.canBrowse)
        XCTAssertNil(fixture.profile)
    }

    func testAnUnreadableLocalStreamIsANetworkFailureNotAnUnplayableFile() async throws {
        let fixture = HintConnection()
        let owner = try await signedIn(fixture)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let lease = try XCTUnwrap(owner.lifetime)
        // Matroska goes to the local engine, and the refused loopback address
        // answers no range: a dropped connection or a server restarting.
        let request = NativePlaybackRequest(
            authority: identity.authority, file: try XCTUnwrap(UUID(uuidString: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee")),
            logical: UUID(), kind: .movie, title: "Fixture movie", startMS: 0,
            facts: EngineFacts(fileExtension: "mkv", videoCodec: "h264", audioCodec: "aac", colorTransfer: nil,
                               localEngine: true, primaryRefused: false))
        do {
            try await owner.play(request)
            XCTFail("an unreadable stream played")
        } catch PlaybackTransportError.ticketUnavailable {}
        XCTAssertEqual(fixture.tickets, 1)
        XCTAssertNil(owner.playbackStop, "bytes that were never read made the file unplayable")
        XCTAssertEqual(owner.playback.phase, .idle)
        XCTAssertTrue(owner.localSurface.subviews.isEmpty)
        XCTAssertEqual(owner.session.state.identity, identity)
        XCTAssertTrue(owner.lifetime === lease)
        XCTAssertTrue(owner.canBrowse)
    }

    // MARK: - Helpers

    private func started(_ fixture: HintConnection) throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        return owner
    }
    private func signedIn(_ fixture: HintConnection) async throws -> NativeAuthorityOwner {
        let owner = try started(fixture)
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
        return owner
    }
    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<250 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled connectivity transition did not complete")
        throw NativeRequestError.stale
    }
    /// Lets queued lifecycle effects run before asserting that nothing happened.
    private func settle() async throws {
        for _ in 0..<10 { await Task.yield() }
        try await Task.sleep(for: .milliseconds(150))
    }
}

/// `SessionAPIFixture`'s account API plus the engineering browse, a playback
/// ticket and a loopback media address (refused unless `mediaPort` names a
/// listener, or real with `playback`), with counted route dials, retirements
/// and tickets, paths that go unanswered on request, and an optional
/// direct-route profile.
@MainActor
final class HintConnection: NativeConnectionPort {
    let api = SessionAPIFixture()
    let store = MemorySecretStore()
    /// Paths that fail as unanswered (no route, no response) this many times.
    var unanswered: [String: Int] = [:]
    /// Paths that the server itself answers with this error.
    var refusals: [String: Int] = [:]
    /// Report the route as the direct bridge (a loopback listener the system
    /// may reclaim while the app is suspended).
    var direct = false
    /// Port 9 on loopback refuses: an item fails without leaving the device.
    var mediaPort: UInt16 = 9
    /// A real authenticated media origin and its stream: the catalog movie is
    /// its media, the ticket path asks it for tickets and media goes to it.
    var playback: (origin: AuthenticatedPlaybackFixture, stream: URL)?
    /// Other films of the same library, by their files.
    var others: [UUID: (origin: AuthenticatedPlaybackFixture, stream: URL)] = [:]
    /// Dials that retire the old route and then find none, as the direct
    /// bridge does with no network.
    var failingDials = 0
    var dialFailure: NativeConnectionFailure = .directUnavailable
    /// Issued delivery bindings and exact observations, in arrival order.
    var journalAnswer: ((String, String, Data?) throws -> NativeResponse?)?
    private(set) var begins: [ViewingBegin] = []
    private var bindings: [String: ViewingBinding] = [:]
    private(set) var progressWrites: [ViewingObservation] = []
    /// Refuse an observation while leaving Begin available.
    var progressStatus: Int?
    /// Hold every progress write until `releaseProgress()`.
    var holdProgress = false
    private var progressGates: [CheckedContinuation<Void, Never>] = []
    func releaseProgress() {
        let gates = progressGates
        progressGates.removeAll()
        holdProgress = false
        for gate in gates { gate.resume() }
    }
    private(set) var connects = 0
    private(set) var reconnects = 0
    private(set) var networkHints = 0
    func networkChanged() { networkHints += 1 }
    private(set) var invalidations = 0
    private(set) var tickets = 0
    private var movie: String { playback?.origin.mediaID.uuidString.lowercased() ?? "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee" }
    private let library = "dddddddd-dddd-4ddd-8ddd-dddddddddddd"

    var profile: ConnectionProfile? {
        guard let profile = api.profile else { return nil }
        guard direct else { return profile }
        return ConnectionProfile(savedEndpoint: profile.savedEndpoint, identity: profile.identity,
                                 serverId: profile.serverId, direct: true)
    }
    var beforeInvalidate: (@MainActor () -> Void)? {
        get { api.beforeInvalidate }
        set { api.beforeInvalidate = newValue }
    }
    func invalidate() {
        invalidations += 1
        api.invalidate()
    }
    func reconnect(input: String) async throws -> ConnectionProfile {
        reconnects += 1
        return try await connect(input: input)
    }
    func connect(input: String) async throws -> ConnectionProfile {
        connects += 1
        if failingDials > 0 {
            failingDials -= 1
            api.invalidate()
            throw DirectConnectionHost.Failure.refused(dialFailure)
        }
        _ = try await api.connect(input: input)
        guard let profile = self.profile else { throw DirectConnectionHost.Failure.stale }
        return profile
    }
    func mediaEndpoint(mediaID: UUID, lifetime: NativeResourceLifetime) throws -> NativeMediaEndpoint {
        try lifetime.requireCurrent()
        guard profile != nil else { throw DirectConnectionHost.Failure.unavailable }
        let url = others[mediaID]?.stream ?? playback?.stream
            ?? URL(string: "http://127.0.0.1:\(mediaPort)/__ferrex_connect/fixture/api/v1/stream/\(mediaID.uuidString.lowercased())")!
        return NativeMediaEndpoint(mediaID: mediaID, lifetime: lifetime) { [weak self] in
            guard self?.profile != nil else { throw DirectConnectionHost.Failure.stale }
            return url
        }
    }
    func request(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?) async throws -> (Data, Int) {
        // Without a route nothing is answered, as DirectConnectionHost.
        guard api.profile != nil else { throw DirectConnectionHost.Failure.unavailable }
        if let remaining = unanswered[path], remaining > 0 {
            unanswered[path] = remaining - 1
            api.lifecycle.append(.init(path: path, method: method, query: query, headers: headers, body: body))
            throw DirectConnectionHost.Failure.unavailable
        }
        if let status = refusals[path] { return (Data(), status) }
        let signedIn = headers["Authorization"]?.hasPrefix("Bearer access-") == true
        if signedIn, let other = others.first(where: { path == "api/v1/stream/\($0.key.uuidString.lowercased())/ticket" })?.value {
            tickets += 1
            return try await ticket(other)
        }
        switch path {
        case "api/v1/media/query" where signedIn:
            return (try json(["status": "success", "data": [["id": ["Movie": movie]]]]), 200)
        case "api/v1/media/references:resolve" where signedIn:
            let request = try XCTUnwrap(try JSONSerialization.jsonObject(with: XCTUnwrap(body)) as? [String: Any])
            let item = nativeMovieFixture(movie, in: library, title: "Fixture movie", filename: "Fixture movie.mp4")
            return (try json(["status": "success", "data": ["schema_version": 1,
                "request_id": request["request_id"] ?? "", "authority": request["expected"] ?? [String: Any](),
                "items": [["media_id": ["Movie": movie], "library_id": library, "reference": ["Movie": item]]]]]), 200)
        case "api/v1/stream/\(movie)/ticket" where signedIn:
            tickets += 1
            if let playback { return try await ticket(playback) }
            return (try json(["status": "success", "data": [
                "access_token": "fp1.\(movie).\(UUID().uuidString.lowercased()).\(String(repeating: "a", count: 43))",
                "expires_in": 300, "transport": "cookie_v1", "cookie_name": "ferrex_playback_v1"]]), 200)
        default:
            return try await api.request(path: path, query: query, method: method, headers: headers, body: body)
        }
    }
    /// The origin's own ticket answer over HTTP, with its credential.
    private func ticket(_ playback: (origin: AuthenticatedPlaybackFixture, stream: URL)) async throws -> (Data, Int) {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.urlCache = nil
        let session = URLSession(configuration: configuration)
        defer { session.finishTasksAndInvalidate() }
        let (data, response) = try await session.data(for: playback.origin.ticketRequest(stream: playback.stream))
        return (data, (response as? HTTPURLResponse)?.statusCode ?? 502)
    }
    func exchange(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?,
                  limit: Int) async throws -> NativeExchange {
        guard api.profile != nil else { throw DirectConnectionHost.Failure.unavailable }
        if headers["Authorization"]?.hasPrefix("Bearer access-") == true,
           let answer = try journalAnswer?(path, method, body) {
            return NativeExchange(body: answer.body, status: answer.status, headers: answer.headers)
        }
        if method == "POST", headers["Authorization"]?.hasPrefix("Bearer access-") == true {
            // Shared hydration uses the bounded session exchange. Keep the
            // same reference fixture and simulated outages as the initial query.
            if path == "api/v1/media/references:resolve" {
                let (data, status) = try await request(path: path, query: query, method: method, headers: headers, body: body)
                guard data.count <= limit else { throw DirectConnectionHost.Failure.tooLarge }
                return NativeExchange(body: data, status: status, headers: [:])
            }
            if path == "api/v1/watch/viewings" {
                let begin = try JSONDecoder().decode(ViewingBegin.self, from: XCTUnwrap(body))
                begins.append(begin)
                let device = try XCTUnwrap(UUID(uuidString: XCTUnwrap(api.logins.last?.device_info.device_id)))
                let binding = bindings[begin.command_id] ?? WatchFixture.binding(begin.media_id, device: device)
                bindings[begin.command_id] = binding
                return NativeExchange(body: try WatchFixture.success(binding).body, status: 200, headers: [:])
            }
            if path.hasPrefix("api/v1/watch/viewings/"), path.hasSuffix("/observations") {
                let sent = try JSONDecoder().decode(ViewingObservation.self, from: XCTUnwrap(body))
                XCTAssertEqual(path, "api/v1/watch/viewings/\(sent.binding.viewing_id)/observations")
                XCTAssertTrue(bindings.values.contains(sent.binding))
                progressWrites.append(sent)
                if holdProgress { await withCheckedContinuation { progressGates.append($0) } }
                if let progressStatus { return NativeExchange(body: Data(), status: progressStatus, headers: [:]) }
                return NativeExchange(body: try WatchFixture.success(WatchFixture.receipt(sent)).body, status: 200, headers: [:])
            }
        }
        return try await api.exchange(path: path, query: query, method: method, headers: headers, body: body, limit: limit)
    }
    private func json(_ value: [String: Any]) throws -> Data { try JSONSerialization.data(withJSONObject: value) }
}
#endif
