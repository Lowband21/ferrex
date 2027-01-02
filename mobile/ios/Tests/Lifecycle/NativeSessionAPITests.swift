#if os(iOS)
import AVFoundation
import Foundation
import Network
import FerrexConnectFfi
import FerrexPresentationCore
import XCTest
@testable import FerrexFoundation

/// The product session API over the production owner and the real Rust
/// lifecycle, with controlled server answers. Sockets use a real loopback
/// WebSocket server. No real server, direct bridge or device is involved.
@MainActor
final class NativeSessionAPITests: XCTestCase {
    private let alice = SessionAPIFixture.account("alice")
    private let bob = SessionAPIFixture.account("bob")

    func testSessionStateProjectsConnectSignInSignOutAndReconnect() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { fixture.completeLogin(); owner.stop() }
        XCTAssertEqual(owner.session.state, .noServer(nil))
        try await owner.connect(input: "https://one.example")
        try await eventually {
            if case .signedOut(_, .noSession) = owner.session.state { return true }
            return false
        }
        let server = try XCTUnwrap(owner.session.state.server)
        XCTAssertTrue(owner.session.state.needsSignIn)
        XCTAssertNotNil(owner.session.view)

        fixture.delayLogin = true
        let login = Task { try await owner.login(username: "alice", password: "fixture") }
        try await eventually { fixture.loginGate != nil }
        XCTAssertEqual(owner.session.state, .authenticating(server: server))
        fixture.completeLogin()
        try await login.value
        try await eventually { owner.session.state.identity != nil }
        let identity = try XCTUnwrap(owner.session.state.identity)
        XCTAssertEqual(identity.account, alice)
        XCTAssertEqual(identity.server, server)
        XCTAssertEqual(identity.access.accountId, alice)
        XCTAssertEqual(identity.deviceID, owner.deviceID)

        try await owner.logout()
        XCTAssertEqual(owner.session.state, .signedOut(server: server, reason: .signedOut))
        XCTAssertNil(owner.session.view)
        do { _ = try await owner.send(NativeRequest(path: "api/v1/probe")); XCTFail("signed-out session sent a request") }
        catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }

        // Signing in after sign-out brings the same server back by itself.
        fixture.delayLogin = false
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity?.account == self.alice }
        XCTAssertEqual(owner.session.state.identity?.deviceID, identity.deviceID)
        owner.revoke()
        XCTAssertEqual(owner.session.state, .idle(server: server))
    }

    func testColdStartPublishesTheRememberedServerOrTheStorageFailure() async throws {
        let store = MemorySecretStore()
        let first = try started(SessionAPIFixture(), store: store)
        try await signIn(first, "alice")
        let server = try XCTUnwrap(first.session.state.server)
        first.stop()

        let relaunched = try started(SessionAPIFixture(), store: store)
        XCTAssertEqual(relaunched.session.state, .idle(server: server), "a cold launch must not show server entry")
        relaunched.stop()

        store.fail(.unavailable(-25308)) // errSecInteractionNotAllowed before first unlock
        let locked = NativeAuthorityOwner(store: store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: SessionAPIFixture(), platformEvents: false)
        defer { store.fail(nil); locked.stop() }
        XCTAssertThrowsError(try locked.start())
        XCTAssertEqual(locked.session.state, .failed(.secureStorageUnavailable))
    }

    func testConnectFailuresAreTypedAndPublished() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        do { try await owner.connect(input: "http://example.invalid"); XCTFail("plain HTTP admitted") }
        catch { XCTAssertEqual(error as? NativeSessionFailure, .connection(.insecureAddress)) }
        XCTAssertEqual(owner.session.state, .failed(.connection(.insecureAddress)))
        do { try await owner.connect(input: "ftp://example.invalid"); XCTFail("non-HTTP address admitted") }
        catch { XCTAssertEqual(error as? NativeSessionFailure, .connection(.invalidAddress)) }
        do { try await owner.connect(input: "   "); XCTFail("blank address admitted") }
        catch { XCTAssertEqual(error as? NativeSessionFailure, .connection(.invalidAddress)) }
        XCTAssertEqual(owner.session.state, .failed(.connection(.invalidAddress)))
        try await owner.connect(input: "https://one.example")
        try await eventually { owner.session.state.needsSignIn }
    }

    func testCancellationBeforeDispatchDoesNotSendOrInvalidateAccess() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let path = "api/v1/users/me/content-access"
        let verifications = fixture.count(path)
        var write = NativeRequest(.put, path: "api/v1/probe", evidence: .accessMutation)
        write.replayAfterRefresh = false
        let pending = Task { @MainActor [write] in try await owner.send(write) }
        pending.cancel() // Still on the main actor. Nothing could have left yet.
        do { _ = try await pending.value; XCTFail("cancelled mutation answered") }
        catch is CancellationError {}
        try await settle()
        XCTAssertFalse(fixture.product.contains { $0.path == write.path })
        XCTAssertEqual(fixture.count(path), verifications)
    }

    func testCancellationAfterDispatchRechecksOnlyTheCurrentPolicyWithoutResending() async throws {
        let fixture = SessionAPIFixture()
        fixture.gateHonorsCancellation = true
        let owner = try started(fixture)
        defer { fixture.complete(); owner.stop() }
        try await signIn(owner, "alice")
        let path = "api/v1/users/me/content-access"
        let verifications = fixture.count(path)
        var write = NativeRequest(.put, path: fixture.gatePath, evidence: .accessMutation)
        write.replayAfterRefresh = false
        let pending = Task { @MainActor [write] in try await owner.send(write) }
        try await eventually { fixture.gate != nil }
        pending.cancel()
        do { _ = try await pending.value; XCTFail("cancelled mutation answered") }
        catch is CancellationError {}
        try await eventually { fixture.count(path) > verifications }
        XCTAssertEqual(fixture.product.filter { $0.path == write.path }.count, 1)
    }

    func testSingleAttemptMutationReportsTheFirstUnauthorizedWithoutReplaying() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        fixture.rejected = ["access-alice-1"]
        var write = NativeRequest(.delete, path: "api/v1/probe")
        write.replayAfterRefresh = false
        let refused = try await owner.send(write)
        XCTAssertEqual(refused.status, 401)
        try await eventually { fixture.refreshCount == 1 }
        try await settle()
        XCTAssertEqual(fixture.product.filter { $0.path == write.path }.count, 1)
    }

    func testUnauthorizedRequestsShareOneRefreshAndReplayWithTheRotatedToken() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        fixture.rejected = ["access-alice-1"]
        let sends = (0..<4).map { index in
            Task { try await owner.send(NativeRequest(path: "api/v1/probe/\(index)")) }
        }
        for send in sends {
            let response = try await send.value
            XCTAssertEqual(response.status, 200)
        }
        XCTAssertEqual(fixture.refreshCount, 1, "concurrent 401s must join one single-flight refresh")
        let bearers = fixture.product.map { $0.headers["Authorization"] ?? "" }
        XCTAssertGreaterThanOrEqual(bearers.filter { $0 == "Bearer access-alice-1" }.count, 1)
        XCTAssertEqual(bearers.filter { $0 == "Bearer access-alice-2" }.count, 4, "each request ends with one replay on the new token")
        XCTAssertTrue(bearers.allSatisfy { $0 == "Bearer access-alice-1" || $0 == "Bearer access-alice-2" })
        try await eventually { owner.session.state.identity?.account == self.alice }
        let next = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(next.status, 200)
        XCTAssertEqual(fixture.product.last?.headers["Authorization"], "Bearer access-alice-2")
    }

    func testJournaledMutationRotatesTheTokenWithoutResendingInsideTheTransport() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        fixture.rejected = ["access-alice-1"]
        let request = NativeRequest(.delete, path: "api/v1/watch/progress/aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
        let answer = try await owner.send(request, retryAfterRotation: false)
        XCTAssertEqual(answer.status, 401)
        XCTAssertEqual(fixture.refreshCount, 1)
        XCTAssertEqual(fixture.product.filter { $0.path == request.path }.count, 1)
        try await eventually { owner.session.state.identity?.account == self.alice }
        let next = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(next.status, 200)
        XCTAssertEqual(fixture.product.last?.headers["Authorization"], "Bearer access-alice-2")
    }

    func testRefusedRefreshExpiresSessionAndFencesTheWaitingRequest() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let server = try XCTUnwrap(owner.session.state.server)
        fixture.rejected = ["access-alice-1"]
        fixture.refreshStatus = 401
        do { _ = try await owner.send(NativeRequest(path: "api/v1/probe")); XCTFail("expired login answered") }
        catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        try await eventually { owner.session.state == .expired(server: server) }
        XCTAssertTrue(owner.session.state.needsSignIn)
        XCTAssertEqual(fixture.refreshCount, 1)
    }

    func testAccountSwitchFencesALateAnswerFromTheOldSession() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { fixture.complete(); owner.stop() }
        try await signIn(owner, "alice")
        let pending = Task { try await owner.send(NativeRequest(path: fixture.gatePath)) }
        try await eventually { fixture.gate != nil }
        try await owner.login(username: "bob", password: "fixture")
        try await eventually { owner.session.state.identity?.account == self.bob }
        fixture.complete() // the old server answer arrives after the switch
        do { _ = try await pending.value; XCTFail("old session's answer was delivered") }
        catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        XCTAssertEqual(fixture.product.first?.headers["Authorization"], "Bearer access-alice-1")
        let current = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(try current.decodeEnvelope(SessionAPIFixture.Probe.self).account, bob)
    }

    func testCallerCancellationEndsTheRequestAndReportsNothing() async throws {
        let fixture = SessionAPIFixture()
        fixture.gateHonorsCancellation = true
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let probes = fixture.count("api/v1/setup/status")
        let pending = Task { try await owner.send(NativeRequest(path: fixture.gatePath)) }
        try await eventually { fixture.gate != nil }
        pending.cancel()
        do { _ = try await pending.value; XCTFail("cancelled request answered") }
        catch { XCTAssertTrue(error is CancellationError, "\(error)") }
        try await settle()
        XCTAssertEqual(fixture.count("api/v1/setup/status"), probes, "a cancellation is not reachability evidence")
        XCTAssertEqual(owner.session.state.identity?.account, alice)
    }

    func testTransportFailureReportsReachabilityOnlyWhenAsked() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let probes = fixture.count("api/v1/setup/status")
        do { _ = try await owner.send(NativeRequest(path: "api/v1/offline", evidence: [])); XCTFail("no answer was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .unreachable) }
        try await settle()
        XCTAssertEqual(fixture.count("api/v1/setup/status"), probes)
        do { _ = try await owner.send(NativeRequest(path: "api/v1/offline")); XCTFail("no answer was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .unreachable) }
        try await eventually { fixture.count("api/v1/setup/status") > probes }
    }

    /// A proxy answers at once for a server that is away. Our server names
    /// its run in every answer, so a gateway error without one is no answer:
    /// the session finds out and tells when the server is back.
    func testAProxysAnswerInPlaceOfTheServerIsAnOutage() async throws {
        let fixture = SessionAPIFixture()
        let own = ScriptedAnswer(status: 503, headers: ["X-Ferrex-Boot": "one"])
        let proxy = ScriptedAnswer(status: 502, headers: [:])
        let owner = try started(fixture)
        defer { owner.stop(); fixture.stop(); own.unregister(); proxy.unregister() }
        try await signIn(owner, "alice")
        let probes = fixture.count("api/v1/setup/status")
        let returns = owner.session.restorations

        fixture.scripted = own
        let refused = try await owner.send(NativeRequest(path: fixture.scriptedPath))
        XCTAssertEqual(refused.status, 503)
        fixture.scripted = proxy
        do { _ = try await owner.send(NativeRequest(path: fixture.scriptedPath, evidence: [])); XCTFail("a proxy's answer was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .unreachable) }
        try await settle()
        XCTAssertEqual(fixture.count("api/v1/setup/status"), probes, "the server said it, or nobody asked")
        XCTAssertEqual(owner.session.restorations, returns)

        do { _ = try await owner.send(NativeRequest(path: fixture.scriptedPath)); XCTFail("a proxy's answer was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .unreachable) }
        try await eventually { fixture.count("api/v1/setup/status") > probes }
        try await eventually { owner.session.restorations > returns }
        XCTAssertEqual(owner.session.state.identity?.account, alice)
    }

    func testAnAnswerOverTheCapIsRefusedWithoutReportingAnOutage() async throws {
        let fixture = SessionAPIFixture()
        // Announced over the cap and never sent: an answer is only possible
        // if the body is waited for.
        let answer = ScriptedAnswer(headers: ["Content-Length": String(NativePreparedRequest.maximumBodyBytes + 1)])
        fixture.scripted = answer
        let owner = try started(fixture)
        defer { owner.stop(); fixture.stop(); answer.unregister() }
        try await signIn(owner, "alice")
        let probes = fixture.count("api/v1/setup/status")
        do { _ = try await owner.send(NativeRequest(path: fixture.scriptedPath)); XCTFail("an answer over the cap was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .tooLarge) }
        try await settle()
        XCTAssertEqual(fixture.count("api/v1/setup/status"), probes, "an answer that arrived is not reachability evidence")
        XCTAssertEqual(owner.session.state.identity?.account, alice)
    }

    /// A request's own limit: an answer announced over it is refused before
    /// its body, one that streams past it is cut off once it has, and one at
    /// the limit arrives whole. The port is handed the limit held to 32 MiB.
    func testARequestsOwnLimitRefusesItsAnswerWithoutDownloadingIt() async throws {
        let fixture = SessionAPIFixture()
        let limit = 64 * 1024
        let announced = ScriptedAnswer(headers: ["Content-Length": String(limit + 1)], bodyBytes: limit + 1,
                                       bodyDelay: .seconds(2), pause: .milliseconds(100))
        let streamed = ScriptedAnswer(headers: [:], bodyBytes: 64 * limit, pause: .milliseconds(1))
        let whole = ScriptedAnswer(headers: ["Content-Length": String(limit)], bodyBytes: limit)
        fixture.scripted = announced
        let owner = try started(fixture)
        defer { owner.stop(); fixture.stop(); announced.unregister(); streamed.unregister(); whole.unregister() }
        try await signIn(owner, "alice")
        let probes = fixture.count("api/v1/setup/status")
        let request = NativeRequest(path: fixture.scriptedPath, evidence: [.reachability, .accessRefusal],
                                    maximumResponseBytes: limit)

        do { _ = try await owner.send(request); XCTFail("an answer announced over the request's limit was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .tooLarge) }
        XCTAssertEqual(fixture.limits.last, limit)
        try await eventually { announced.stopped }
        XCTAssertLessThanOrEqual(announced.delivered, ScriptedAnswer.piece, "the body was read before the answer was refused")

        fixture.scripted = streamed
        do { _ = try await owner.send(request); XCTFail("an answer streaming past the request's limit was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .tooLarge) }
        try await eventually { streamed.stopped }
        XCTAssertGreaterThan(streamed.delivered, limit, "refused before it passed the limit")
        XCTAssertLessThan(streamed.delivered, streamed.bodyBytes / 2, "the transfer went on after the refusal")

        fixture.scripted = whole
        let answered = try await owner.send(request)
        XCTAssertEqual(answered.body, ScriptedAnswer.body(limit))

        _ = try await owner.send(NativeRequest(path: "api/v1/probe", maximumResponseBytes: .max))
        XCTAssertEqual(fixture.limits.last, NativePreparedRequest.maximumBodyBytes, "Held to the seam's limit")
        _ = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(fixture.limits.last, NativePreparedRequest.maximumBodyBytes, "The seam's limit by default")
        do { _ = try await owner.send(NativeRequest(path: "api/v1/probe", maximumResponseBytes: 8)); XCTFail("a port's answer over the limit was returned") }
        catch { XCTAssertEqual(error as? NativeRequestError, .tooLarge, "The owner holds a port that answers whole to the limit") }
        try await settle()
        XCTAssertEqual(fixture.count("api/v1/setup/status"), probes, "an answer that arrived is not reachability evidence")
        XCTAssertEqual(owner.session.state.identity?.account, alice)
    }

    func testOnlyACurrentAccessMutationAsksForFreshLibraryAccess() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let path = "api/v1/users/me/content-access"
        let verifications = fixture.count(path)
        _ = try await owner.send(NativeRequest(.put, path: "api/v1/probe"))
        _ = try await owner.send(NativeRequest(.put, path: "api/v1/forbidden", evidence: .accessMutation))
        try await settle()
        XCTAssertEqual(fixture.count(path), verifications)
        _ = try await owner.send(NativeRequest(.put, path: "api/v1/probe", evidence: .accessMutation))
        try await eventually { fixture.count(path) > verifications }
    }

    func testAccessRefusalEvidenceVerifiesAccessAgain() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let verifications = fixture.count("api/v1/users/me/content-access")
        let plain = try await owner.send(NativeRequest(path: "api/v1/forbidden"))
        XCTAssertEqual(plain.status, 403)
        try await settle()
        XCTAssertEqual(fixture.count("api/v1/users/me/content-access"), verifications)
        let content = try await owner.send(NativeRequest(path: "api/v1/forbidden", evidence: [.reachability, .accessRefusal]))
        XCTAssertEqual(content.status, 403)
        try await eventually { fixture.count("api/v1/users/me/content-access") > verifications }
    }

    func testResponsesCarryStatusHeadersAndTypedBodies() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let missing = try await owner.send(NativeRequest(path: "api/v1/missing"))
        XCTAssertEqual(missing.status, 404)
        XCTAssertFalse(missing.isSuccess)
        XCTAssertThrowsError(try missing.requireSuccess()) { XCTAssertEqual($0 as? NativeRequestError, .http(status: 404)) }

        let ok = try await owner.send(.json(.post, path: "api/v1/catalog", body: ["query": "dune"],
                                            query: [.init("limit", "5")], accept: .flatBuffers))
        XCTAssertEqual(ok.header("X-Ferrex-Probe"), "1")
        XCTAssertEqual(try ok.decodeEnvelope(SessionAPIFixture.Probe.self), .init(account: alice, path: "api/v1/catalog"))
        XCTAssertThrowsError(try ok.decodeJSON([String].self)) { XCTAssertEqual($0 as? NativeRequestError, .undecodable) }
        let sent = try XCTUnwrap(fixture.product.last)
        XCTAssertEqual(sent.method, "POST")
        XCTAssertEqual(sent.query, [URLQueryItem(name: "limit", value: "5")])
        XCTAssertEqual(sent.headers["Accept"], "application/x-flatbuffers")
        XCTAssertEqual(sent.headers["Content-Type"], "application/json")
        XCTAssertEqual(sent.headers["Authorization"], "Bearer access-alice-1")
        XCTAssertEqual(try JSONDecoder().decode([String: String].self, from: XCTUnwrap(sent.body)), ["query": "dune"])

        _ = try await owner.send(NativeRequest(.put, path: "api/v1/blob", body: .flatBuffers(Data([1, 2, 3]))))
        XCTAssertEqual(fixture.product.last?.headers["Content-Type"], "application/x-flatbuffers")
        XCTAssertEqual(fixture.product.last?.body, Data([1, 2, 3]))
    }

    func testAnAnswerTellsWhichRunOfTheServerGaveIt() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        var boots: [String] = []
        owner.onServerBoot = { boots.append($0) }
        // A server from before this says nothing.
        _ = try await owner.send(NativeRequest(path: "api/v1/catalog"))
        XCTAssertEqual(boots, [])
        for (boot, status) in [("one", 200), ("two", 503)] {
            fixture.deviceExchange = { _ in NativeExchange(body: Data(), status: status, headers: ["x-ferrex-boot": boot]) }
            _ = try await owner.send(NativeRequest(path: "api/v1/catalog"))
        }
        XCTAssertEqual(boots, ["one", "two"])
    }

    func testSeamRefusesOwnedHeadersBadPathsAndUnverifiedSessions() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await owner.connect(input: "https://one.example")
        try await eventually { owner.session.state.needsSignIn }
        do { _ = try await owner.send(NativeRequest(path: "api/v1/probe")); XCTFail("unverified session sent a request") }
        catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }
        XCTAssertThrowsError(try owner.openWebSocket(NativeWebSocketRequest(path: "api/v1/remote"))) {
            XCTAssertEqual($0 as? NativeRequestError, .notReady)
        }
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity != nil }
        let refusals: [(NativeRequest, NativeRequestError)] = [
            (NativeRequest(path: "api/v1/probe", headers: ["Authorization": "Bearer stolen"]), .forbiddenHeader("Authorization")),
            (NativeRequest(path: "api/v1/probe", headers: ["cookie": "a=b"]), .forbiddenHeader("cookie")),
            (NativeRequest(path: "api/v1/probe", headers: ["X-Note": "a\r\nHost: evil"]), .invalidHeader),
            (NativeRequest(path: "api/v1/../../escape"), .invalidPath),
            (NativeRequest(path: "https://evil.example/api"), .invalidPath),
            (NativeRequest(path: "api/v1/%2e%2e/x"), .invalidPath),
            (NativeRequest(path: ""), .invalidPath),
        ]
        for (request, expected) in refusals {
            do { _ = try await owner.send(request); XCTFail("refused request was sent") }
            catch { XCTAssertEqual(error as? NativeRequestError, expected) }
        }
        XCTAssertThrowsError(try owner.openWebSocket(NativeWebSocketRequest(path: "api/v1/remote", headers: ["Origin": "https://evil"]))) {
            XCTAssertEqual($0 as? NativeRequestError, .forbiddenHeader("Origin"))
        }
        XCTAssertTrue(fixture.product.isEmpty)
    }

    func testWebSocketCarriesTheBearerWithoutOriginAndIsRetiredWithItsSession() async throws {
        let server = try LoopbackWebSocketServer()
        defer { server.stop() }
        let fixture = SessionAPIFixture()
        fixture.socketRoute = try await server.start()
        let owner = try started(fixture)
        defer { owner.stop(); fixture.stop() }
        try await signIn(owner, "alice")
        let socket = try owner.openWebSocket(NativeWebSocketRequest(path: "api/v1/remote"))
        XCTAssertEqual(String(describing: socket), "NativeWebSocket([REDACTED])")
        try await socket.send(.text("hello"))
        let echoed = try await socket.receive()
        XCTAssertEqual(echoed, .text("hello"))
        try await socket.send(.binary(Data([7, 8])))
        let binary = try await socket.receive()
        XCTAssertEqual(binary, .binary(Data([7, 8])))
        let upgrade = try XCTUnwrap(server.upgrades.first)
        XCTAssertEqual(upgrade["authorization"], "Bearer access-alice-1")
        XCTAssertNil(upgrade["origin"], "the direct bridge refuses requests with an Origin")

        let waiting = Task { try await socket.receive() }
        try await settle()
        try await owner.login(username: "bob", password: "fixture")
        do { _ = try await waiting.value; XCTFail("a retired socket delivered a message") }
        catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        XCTAssertFalse(socket.isOpen)
        do { try await socket.send(.text("late")); XCTFail("a retired socket sent") }
        catch { XCTAssertEqual(error as? NativeRequestError, .stale) }

        try await eventually { owner.session.state.identity?.account == self.bob }
        let next = try owner.openWebSocket(NativeWebSocketRequest(path: "api/v1/remote"))
        try await next.ping()
        next.close()
        do { _ = try await next.receive(); XCTFail("a closed socket delivered a message") }
        catch { XCTAssertEqual(error as? NativeRequestError, .closed) }
        XCTAssertEqual(server.upgrades.last?["authorization"], "Bearer access-bob-1")
    }

    func testWebSocketURLFollowsTheRouteSchemeAndRefusesEscapes() throws {
        let https = try DirectConnectionHost.webSocketURL(route: URL(string: "https://media.example/base")!,
                                                          path: "api/v1/remote", query: [URLQueryItem(name: "v", value: "1")])
        XCTAssertEqual(https.absoluteString, "wss://media.example/base/api/v1/remote?v=1")
        let direct = try DirectConnectionHost.webSocketURL(route: URL(string: "http://127.0.0.1:4100/__ferrex_connect/cap")!,
                                                           path: "/api/v1/remote", query: [])
        XCTAssertEqual(direct.absoluteString, "ws://127.0.0.1:4100/__ferrex_connect/cap/api/v1/remote")
        XCTAssertThrowsError(try DirectConnectionHost.webSocketURL(route: URL(string: "https://media.example")!,
                                                                   path: "api/../../x", query: []))
    }

    func testAppIdentitySuppliesDeviceNameSelectionKeyAndCapabilities() async throws {
        let identity = NativeClientIdentity(keychainService: "org.ferrex.tests", selectionKey: "product-selection-v1",
            deviceName: "  Living Room iPhone \n",
            capabilities: ConnectionCapabilities(canQuit: true, canChangeServer: true, canResetConnection: true,
                                                 canExportDiagnostics: false, canClearCache: true))
        XCTAssertFalse(identity.capabilities.canQuit)
        XCTAssertEqual(identity.deviceName, "Living Room iPhone")
        XCTAssertEqual(NativeClientIdentity(keychainService: "s", selectionKey: "k", deviceName: " ",
                                            capabilities: identity.capabilities).deviceName, "iPhone")
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let owner = try started(fixture, store: store, identity: identity)
        defer { owner.stop() }
        let requests = HostRequests()
        owner.onHostRequest = { requests.values.append($0) }
        try await signIn(owner, "alice")
        let server = try XCTUnwrap(owner.session.state.server)
        XCTAssertEqual(fixture.deviceNames.last, "Living Room iPhone")
        XCTAssertNotNil(try store.read("product-selection-v1"))
        XCTAssertNil(try store.read(NativeClientIdentity.engineering.selectionKey))
        let kinds = owner.session.view?.actions.map(\.kind) ?? []
        XCTAssertTrue(kinds.contains(.changeServer))
        XCTAssertTrue(kinds.contains(.clearCache))
        XCTAssertTrue(kinds.contains(.resetConnection))
        XCTAssertFalse(kinds.contains(.quit))

        owner.perform(.changeServer)
        XCTAssertEqual(requests.values, [.chooseServer(current: server)])
        XCTAssertNotEqual(availability(.changeServer, in: owner), .enabled)
        owner.cancelServerChoice()
        try await eventually { self.availability(.changeServer, in: owner) == .enabled }
        XCTAssertEqual(owner.session.state.identity?.account, alice)

        owner.perform(.clearCache)
        XCTAssertEqual(requests.values.last, .clearCaches(server: server, account: alice))
    }

    func testResetConnectionForgetsTheServerSessionAndCaches() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let identity = NativeClientIdentity(keychainService: "org.ferrex.tests", selectionKey: "product-selection-v1",
                                            deviceName: "Phone", capabilities: NativeClientIdentity.phoneCapabilities)
        let owner = try started(fixture, store: store, identity: identity)
        defer { owner.stop() }
        let requests = HostRequests()
        owner.onHostRequest = { requests.values.append($0) }
        try await signIn(owner, "alice")
        let server = try XCTUnwrap(owner.session.state.server)
        owner.perform(.resetConnection)
        try await eventually { owner.session.state == .noServer(.resetConnection) }
        try await eventually { requests.values.contains(.clearCaches(server: server, account: nil)) }
        try await eventually { (try? store.read("product-selection-v1")) == Data("null".utf8) }
        do { try await owner.reconnect(); XCTFail("a reset connection reconnected") } catch {}
        XCTAssertEqual(owner.session.state, .noServer(.resetConnection))
    }

    // MARK: - Helpers

    private func started(_ fixture: SessionAPIFixture, store: MemorySecretStore = MemorySecretStore(),
                         identity: NativeClientIdentity = .engineering) throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, identity: identity)
        try owner.start()
        return owner
    }
    private func signIn(_ owner: NativeAuthorityOwner, _ user: String) async throws {
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: user, password: "fixture")
        let account = SessionAPIFixture.account(user)
        try await eventually { owner.session.state.identity?.account == account }
    }
    private func availability(_ kind: ConnectionActionKind, in owner: NativeAuthorityOwner) -> Availability? {
        owner.session.view?.actions.first { $0.kind == kind }?.availability
    }
    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<250 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled session transition did not complete")
        throw NativeRequestError.stale
    }
    /// Lets queued lifecycle effects run before asserting that nothing happened.
    private func settle() async throws {
        for _ in 0..<10 { await Task.yield() }
        try await Task.sleep(for: .milliseconds(150))
    }
}

@MainActor
private final class HostRequests {
    var values: [NativeHostRequest] = []
}

/// Controlled account API. Tokens are `access-<user>-<generation>`; every
/// device login and refresh issues the next generation and retires the
/// previous one, as the server replaces a device's sessions.
@MainActor
final class SessionAPIFixture: NativeConnectionPort {
    struct Sent {
        let path: String
        let method: String
        let query: [URLQueryItem]
        let headers: [String: String]
        let body: Data?
    }
    struct Probe: Decodable, Equatable {
        let account: String
        let path: String
    }
    /// A device login request, decoded strictly: every required key present.
    struct DeviceLogin: Decodable, Equatable {
        struct Device: Decodable, Equatable {
            let device_id: String
            let device_name: String
            let platform: String
            let app_version: String
        }
        let username: String?
        let password: String?
        let two_factor_code: String?
        let oidc_code: String?
        let expected_user_id: String?
        let device_info: Device
        let remember_device: Bool
        let device_public_key: String?
        let device_key_alg: String?
    }
    let gatePath = "api/v1/slow"
    /// Answered by the host's request session, at the limit the seam hands the
    /// port, from `scripted`.
    let scriptedPath = "api/v1/scripted"
    var scripted: ScriptedAnswer?
    private var scriptedSession: BoundedRequestSession?
    private let route = DirectConnectionHost()
    private lazy var sockets = URLSession(configuration: .ephemeral)
    var profile: ConnectionProfile? { route.profile }
    var beforeInvalidate: (@MainActor () -> Void)? {
        get { route.beforeInvalidate }
        set { route.beforeInvalidate = newValue }
    }
    var lifecycle: [Sent] = []
    var product: [Sent] = []
    var deviceExchange: (@MainActor (Sent) async throws -> NativeExchange?)?
    private var pinUsers: Set<String> = []

    func pinCredentials(_ user: String) throws -> Data {
        let next = (issued[user] ?? 0) + 1
        issued[user] = next
        pinUsers.insert(user)
        return try credential(user, generation: next, device: Self.deviceSession(user))
    }
    /// The answer limit the seam handed each product exchange.
    var limits: [Int] = []
    var deviceNames: [String] = []
    var logins: [DeviceLogin] = []
    var playerURL: String?
    var rejected: Set<String> = []
    var refreshStatus: Int?
    /// Refuse device logins with this status.
    var loginStatus: Int?
    /// Answer device logins for this user instead of the one named.
    var loginAnswersFor: String?
    /// Answer refreshes with this device session instead of the login's.
    var refreshDeviceSession: String?
    var refreshCount = 0
    /// The corpus revision access verification reports (a library scan raises it).
    var corpusRevision = 1
    /// The access policy revision verification reports (an access change raises it).
    var policyRevision = 1
    var verifiedServerID = "cccccccc-cccc-4ccc-8ccc-cccccccccccc"
    var delayLogin = false
    var gateHonorsCancellation = false
    var socketRoute: URL?
    var loginGate: CheckedContinuation<Void, Never>?
    var gate: CheckedContinuation<Void, any Error>?
    private var issued: [String: Int] = [:]

    nonisolated static func account(_ user: String) -> String {
        user == "bob" ? "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb" : "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
    }
    /// The server's device session for this phone and `user`.
    nonisolated static func deviceSession(_ user: String) -> String {
        user == "bob" ? "b0b0b0b0-0000-4000-8000-00000000000b" : "a0a0a0a0-0000-4000-8000-00000000000a"
    }
    func completeLogin() { loginGate?.resume(); loginGate = nil }
    func complete() { gate?.resume(); gate = nil }
    func stop() {
        sockets.invalidateAndCancel()
        scriptedSession?.invalidateAndCancel()
    }
    func count(_ path: String) -> Int { lifecycle.filter { $0.path == path }.count }

    func invalidate() { route.invalidate() }
    var holdRoutes = false
    var routeOverride: String?
    var heldRoutes: [CheckedContinuation<Void, Never>] = []
    func connect(input: String) async throws -> ConnectionProfile {
        let profile = try await route.connect(input: routeOverride ?? input)
        // Let an opened connection answer even after its caller has cancelled.
        if holdRoutes { await withCheckedContinuation { heldRoutes.append($0) } }
        return profile
    }
    func mediaEndpoint(mediaID: UUID, lifetime: NativeResourceLifetime) throws -> NativeMediaEndpoint {
        try route.mediaEndpoint(mediaID: mediaID, lifetime: lifetime)
    }

    func request(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?) async throws -> (Data, Int) {
        lifecycle.append(Sent(path: path, method: method, query: query, headers: headers, body: body))
        switch path {
        case "api/v1/setup/status":
            let methods = playerURL.map { ["oidc_player_url": $0] } ?? [:]
            return (try json(["status": "success", "data": methods]), 200)
        case "api/v1/auth/device/login":
            let login = try JSONDecoder().decode(DeviceLogin.self, from: XCTUnwrap(body))
            logins.append(login)
            deviceNames.append(login.device_info.device_name)
            if delayLogin { await withCheckedContinuation { loginGate = $0 } }
            if let loginStatus { return (Data(), loginStatus) }
            if login.oidc_code == nil {
                guard login.username != nil && login.password != nil else { return (Data(), 400) }
            } else if login.username != nil || login.password != nil || login.two_factor_code != nil {
                return (Data(), 400)
            }
            let name = try XCTUnwrap(loginAnswersFor ?? login.username)
            pinUsers.remove(name)
            let next = (issued[name] ?? 0) + 1
            issued[name] = next
            return (try credential(name, generation: next, device: Self.deviceSession(name)), 200)
        case "api/v1/auth/refresh":
            refreshCount += 1
            if let refreshStatus { return (Data(), refreshStatus) }
            let object = try XCTUnwrap(try JSONSerialization.jsonObject(with: XCTUnwrap(body)) as? [String: String])
            let token = try XCTUnwrap(object["refresh_token"])
            let name = String(token.dropFirst("refresh-".count))
            let next = (issued[name] ?? 0) + 1
            issued[name] = next
            return (try credential(name, generation: next, device: refreshDeviceSession ?? Self.deviceSession(name)), 200)
        case "api/v1/auth/logout":
            return (Data(), 204)
        default: break
        }
        guard let name = bearerUser(headers) else { return (Data(), 401) }
        switch path {
        case "api/v1/users/me":
            return (try json(["status": "success", "data": ["id": Self.account(name), "username": name]]), 200)
        case "api/v1/users/me/content-access":
            let formatter = ISO8601DateFormatter()
            let now = Date()
            return (try json(["status": "success", "data": [
                "account_id": Self.account(name), "server_id": verifiedServerID,
                "policy_revision": policyRevision, "corpus_revision": corpusRevision,
                "permitted_library_ids": ["dddddddd-dddd-4ddd-8ddd-dddddddddddd"],
                "verified_at": formatter.string(from: now.addingTimeInterval(-1)),
                "expires_at": formatter.string(from: now.addingTimeInterval(120))],
                "lease": ["version": 2, "request_nonce": headers["x-ferrex-verification-nonce"] ?? "",
                          "server_now": formatter.string(from: now)]]), 200)
        default:
            return (Data(), 404)
        }
    }

    func exchange(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?,
                  limit: Int) async throws -> NativeExchange {
        let sent = Sent(path: path, method: method, query: query, headers: headers, body: body)
        product.append(sent)
        limits.append(limit)
        if let reply = try await deviceExchange?(sent) { return reply }
        if path == gatePath {
            if gateHonorsCancellation {
                try await withTaskCancellationHandler {
                    try await withCheckedThrowingContinuation { gate = $0 }
                } onCancel: {
                    Task { @MainActor [weak self] in
                        self?.gate?.resume(throwing: CancellationError())
                        self?.gate = nil
                    }
                }
            } else {
                try await withCheckedThrowingContinuation { gate = $0 }
            }
        }
        if path == "api/v1/offline" { throw DirectConnectionHost.Failure.unavailable }
        if path == scriptedPath, let scripted {
            let session = scriptedSession ?? ScriptedAnswer.session()
            scriptedSession = session
            return try await DirectConnectionHost.exchange(in: session, route: URL(string: "https://one.example")!,
                                                           path: "api/v1/\(scripted.id)", query: query, method: method,
                                                           headers: headers, body: body,
                                                           limit: limit, isCurrent: { true })
        }
        guard let bearer = headers["Authorization"], !rejected.contains(String(bearer.dropFirst("Bearer ".count))),
              let name = bearerUser(headers) else {
            return NativeExchange(body: Data(), status: 401, headers: [:])
        }
        switch path {
        case "api/v1/users/me":
            return NativeExchange(body: try json(["status": "success", "data": ["id": Self.account(name), "username": name]]),
                                  status: 200, headers: ["content-type": "application/json"])
        case "api/v1/forbidden":
            return NativeExchange(body: Data(), status: 403, headers: [:])
        case "api/v1/missing":
            return NativeExchange(body: try json(["status": "error", "error": "missing"]), status: 404,
                                  headers: ["content-type": "application/json"])
        default:
            return NativeExchange(body: try json(["status": "success", "data": ["account": Self.account(name), "path": path]]),
                                  status: 200, headers: ["x-ferrex-probe": "1", "content-type": "application/json"])
        }
    }

    func openWebSocket(path: String, query: [URLQueryItem], headers: [String: String], maximumMessageBytes: Int) throws -> URLSessionWebSocketTask {
        guard profile != nil, let socketRoute else { throw DirectConnectionHost.Failure.unavailable }
        return try DirectConnectionHost.webSocketTask(in: sockets, route: socketRoute, path: path, query: query,
                                                      headers: headers, maximumMessageBytes: maximumMessageBytes)
    }

    /// The user a current-generation bearer belongs to.
    private func bearerUser(_ headers: [String: String]) -> String? {
        guard let bearer = headers["Authorization"], bearer.hasPrefix("Bearer access-") else { return nil }
        let parts = bearer.dropFirst("Bearer access-".count).split(separator: "-")
        guard parts.count == 2, let generation = Int(parts[1]), issued[String(parts[0])] == generation else { return nil }
        return String(parts[0])
    }
    private func json(_ value: [String: Any]) throws -> Data { try JSONSerialization.data(withJSONObject: value) }
    /// The server's JSON token answer (device login adds more fields; the
    /// client reads the ones both answers share).
    private func credential(_ user: String, generation: Int, device: String) throws -> Data {
        try json(["status": "success", "data": [
            "access_token": "access-\(user)-\(generation)", "session_token": "access-\(user)-\(generation)",
            "refresh_token": "refresh-\(user)", "expires_in": 86_400,
            "session_id": UUID().uuidString.lowercased(), "device_session_id": device,
            "user_id": Self.account(user), "scope": pinUsers.contains(user) ? "playback" : "full", "requires_pin_setup": true]])
    }
}

/// A real loopback WebSocket server that records each upgrade request and
/// echoes text and binary messages.
private final class LoopbackWebSocketServer: @unchecked Sendable {
    enum Failure: Error { case setup }
    private final class Recorder: @unchecked Sendable {
        private let lock = NSLock()
        private var upgrades: [[String: String]] = []
        private var connections: [NWConnection] = []
        private var ready = false
        private var failed = false
        func record(_ headers: [String: String]) { lock.withLock { upgrades.append(headers) } }
        func add(_ connection: NWConnection) { lock.withLock { connections.append(connection) } }
        func state(ready: Bool? = nil, failed: Bool? = nil) {
            lock.withLock {
                if let ready { self.ready = ready }
                if let failed { self.failed = failed }
            }
        }
        var snapshot: (ready: Bool, failed: Bool) { lock.withLock { (ready, failed) } }
        var recorded: [[String: String]] { lock.withLock { upgrades } }
        func drain() -> [NWConnection] {
            lock.withLock {
                let active = connections
                connections.removeAll()
                return active
            }
        }
    }
    private let listener: NWListener
    private let queue: DispatchQueue
    private let recorder: Recorder

    init() throws {
        let recorder = Recorder()
        let queue = DispatchQueue(label: "org.ferrex.tests.websocket")
        self.recorder = recorder
        self.queue = queue
        let options = NWProtocolWebSocket.Options()
        options.autoReplyPing = true
        options.setClientRequestHandler(queue) { _, additionalHeaders in
            var fields: [String: String] = [:]
            for header in additionalHeaders { fields[header.name.lowercased()] = header.value }
            recorder.record(fields)
            return NWProtocolWebSocket.Response(status: .accept, subprotocol: nil)
        }
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        parameters.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
        listener = try NWListener(using: parameters)
    }

    /// The headers of each upgrade request, names lowercased, in arrival order.
    var upgrades: [[String: String]] { recorder.recorded }

    func start() async throws -> URL {
        let recorder = self.recorder
        let queue = self.queue
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready: recorder.state(ready: true)
            case .failed: recorder.state(failed: true)
            default: break
            }
        }
        listener.newConnectionHandler = { connection in
            recorder.add(connection)
            connection.start(queue: queue)
            Self.echo(connection)
        }
        listener.start(queue: queue)
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while ContinuousClock.now < deadline {
            let state = recorder.snapshot
            if state.failed { throw Failure.setup }
            if state.ready, let port = listener.port {
                return URL(string: "http://127.0.0.1:\(port.rawValue)/__ferrex_connect/fixture")!
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw Failure.setup
    }

    func stop() {
        listener.cancel()
        recorder.drain().forEach { $0.cancel() }
    }

    private static func echo(_ connection: NWConnection) {
        connection.receiveMessage { data, context, _, error in
            guard error == nil, let context,
                  let metadata = context.protocolMetadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata
            else { return }
            switch metadata.opcode {
            case .text, .binary:
                let reply = NWProtocolWebSocket.Metadata(opcode: metadata.opcode)
                let replyContext = NWConnection.ContentContext(identifier: "echo", metadata: [reply])
                connection.send(content: data ?? Data(), contentContext: replyContext, isComplete: true,
                                completion: .contentProcessed { _ in })
                echo(connection)
            case .close:
                connection.cancel()
            default:
                echo(connection)
            }
        }
    }
}
#endif
