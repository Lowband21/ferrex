import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class TVFixture: TVPhoneSession {
    let grant: NativeDeviceGrant
    var deviceGrant: NativeDeviceGrant?
    let code = "ABCD2345"
    let handle = Data(repeating: 42, count: 32).base64EncodedString()
    let digest = String(repeating: "3a", count: 32)
    let id = UUID().deviceWireID
    let wall: Date
    var now = ContinuousClock.now
    var ttl = 90
    var requests: [NativeRequest] = []
    var authenticated: [Bool] = []
    var nameCalls = 0
    var serverID: String?
    var owner: String?
    var deviceName = "Living room"
    var platform = "android"
    var reviewError: NativeResponse?
    var decisionError: NativeResponse?
    var decisionID: String?
    var decisionState = "approved"
    var revision = "2"
    var hold = false
    var suspended: CheckedContinuation<Void, Never>?

    init(grant: NativeDeviceGrant = EnrollmentFixture().grant, wall: Date = Date(timeIntervalSince1970: 1_800_000_000)) {
        self.grant = grant
        self.deviceGrant = grant
        self.wall = wall
    }

    func make(_ link: NativeTVLink? = nil) throws -> NativeTVApproval {
        try NativeTVApproval(session: self, grant: grant, link: link, time: { self.now }, wall: { self.wall })
    }

    var link: String { "ferrex://tv-authorize?version=1&server_id=\(grant.serverID.deviceWireID)&code=\(code)" }
    var decisions: [NativeRequest] { requests.filter { $0.path.hasSuffix("/decision") } }

    func deviceAccountName(for grant: NativeDeviceGrant) async throws -> String {
        XCTAssertEqual(grant, self.grant)
        nameCalls += 1
        return "fixture-user"
    }

    func sendDeviceRequest(_ request: NativeRequest, for grant: NativeDeviceGrant,
                           authenticated: Bool) async throws -> NativeResponse {
        requests.append(request)
        self.authenticated.append(authenticated)
        XCTAssertEqual(grant, self.grant)
        if hold { await withCheckedContinuation { suspended = $0 } }
        return try response(to: request.path)
    }

    func response(to path: String) throws -> NativeResponse {
        let data: [String: Any]
        switch path {
        case "api/v1/auth/tv/capabilities":
            data = ["protocol_version": 1, "server_id": serverID ?? grant.serverID.deviceWireID, "enabled": true,
                    "key_algorithm": "ed25519", "proof_format": "ferrex-tv-proof-v1", "challenge_ttl_seconds": 120,
                    "poll_interval_seconds": 2, "native_client_verified": false]
        case "api/v1/auth/tv/review":
            if let reviewError { return reviewError }
            let device: [String: Any] = [
                "device_id": UUID().deviceWireID, "key_algorithm": "ed25519", "public_key": handle, "platform": platform,
                "app_version": "1", "device_name": deviceName, "user_agent": "Fixture", "remember_device": true,
            ]
            data = ["device": device, "account_id": owner ?? grant.account.deviceWireID, "status": status("pending", "1"),
                    "request_digest": digest, "review_handle": handle]
        case "api/v1/auth/tv/requests/\(id)/decision":
            if let decisionError { return decisionError }
            data = status(decisionState, revision, challenge: decisionID)
        default: XCTFail("unexpected endpoint"); throw NativeRequestError.invalidPath
        }
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": data]))
    }

    private func status(_ state: String, _ revision: String, challenge: String? = nil) -> [String: Any] {
        ["challenge_id": challenge ?? id, "state": state, "revision": revision, "poll_interval_seconds": 2,
         "expires_at": wall.addingTimeInterval(Double(ttl)).ISO8601Format()]
    }
}

@MainActor
final class NativeTVApprovalTests: XCTestCase {
    private func settled(_ model: NativeTVApproval) async {
        for _ in 0..<200 where [.loading, .submitting, .checking].contains(model.step) { await Task.yield() }
        XCTAssertFalse([.loading, .submitting, .checking].contains(model.step))
    }

    func testNativeGrammarSeparatesManualCodesFromExactLinkValues() async throws {
        let server = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        let base = "ferrex://tv-authorize"
        let query = "?version=1&server_id=\(server)&code=ABCD2345"
        let link = try XCTUnwrap(NativeTVLink(base + query))
        XCTAssertEqual(link, NativeTVLink(base + "?code=ABCD2345&version=1&server_id=" + server))
        XCTAssertEqual(link.code, NativeTVCode(" abcd-23 45 "))
        XCTAssertFalse(String(reflecting: link).contains("ABCD2345"))
        XCTAssertFalse(String(reflecting: link.code).contains("ABCD2345"))
        for code in ["", "1234", "ABCDEFGH9", "ABCDEFGI", "ABCDＯ123", "ABC\nD2345", "ßABCD234"] {
            XCTAssertNil(NativeTVCode(code))
        }
        for url in [base + query + "#", base + query + "&", base + query + "&code=ABCD2345",
                    base + query + "&next=elsewhere", base + "/" + query, base + ":80" + query,
                    "ferrex://user@tv-authorize" + query, "FERREX://tv-authorize" + query,
                    base + query.replacingOccurrences(of: server, with: server.uppercased()),
                    base + query.replacingOccurrences(of: "version=1", with: "version=2"),
                    base + query.replacingOccurrences(of: "2345", with: "%32345"),
                    base + query.replacingOccurrences(of: "ABCD", with: "abcd-"),
                    base + query + String(repeating: "Z", count: 260)] {
            XCTAssertNil(NativeTVLink(url))
        }
    }

    func testNewPlatformsKeepTheOriginalReviewAndDigest() async throws {
        for platform in ["webos", "tizen", "Future_TV-2"] {
            let fixture = TVFixture()
            fixture.platform = platform
            let approval = try fixture.make()
            approval.requestReview(fixture.code)
            await settled(approval)
            XCTAssertEqual(approval.step, .review)
            XCTAssertEqual(approval.details?.platform, platform)
            approval.decide(approve: true)
            await settled(approval)
            XCTAssertEqual(approval.step, .approved)
            guard case .json(let body) = fixture.decisions.first?.body else { return XCTFail("missing decision") }
            let data = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
            XCTAssertEqual(data["request_digest"] as? String, fixture.digest)
        }
    }

    func testInvalidPlatformTokenCannotBeApproved() async throws {
        for platform in ["", "webos\n", "future tv", String(repeating: "a", count: 65), "\u{202e}"] {
            let fixture = TVFixture()
            fixture.platform = platform
            let approval = try fixture.make()
            approval.requestReview(fixture.code)
            await settled(approval)
            XCTAssertNil(approval.details)
            approval.decide(approve: true)
            XCTAssertTrue(fixture.decisions.isEmpty)
        }
    }

    func testNoImplicitReviewAndOneBoundDecision() async throws {
        for approve in [true, false] {
            let fixture = TVFixture()
            let approval = try fixture.make(XCTUnwrap(NativeTVLink(fixture.link)))
            approval.decide(approve: approve)
            XCTAssertTrue(fixture.requests.isEmpty)
            XCTAssertEqual(approval.suggestedCode?.value, fixture.code)
            approval.requestReview("abcd-2345")
            approval.requestReview(fixture.code)
            await settled(approval)
            XCTAssertEqual(approval.step, .review)
            XCTAssertEqual(approval.details?.account, "fixture-user")
            XCTAssertEqual(approval.details?.device, "Living room")
            XCTAssertEqual(approval.details?.remembered, true)
            XCTAssertEqual(approval.remainingSeconds, 90)
            XCTAssertEqual(fixture.authenticated, [false, true])
            guard case .json(let payload) = fixture.requests.last?.body else { return XCTFail("missing review") }
            XCTAssertEqual(try JSONDecoder().decode([String: String].self, from: payload), ["code": fixture.code])
            fixture.decisionState = approve ? "issued" : "denied"
            approval.decide(approve: approve)
            approval.decide(approve: !approve)
            await settled(approval)
            XCTAssertEqual(approval.step, approve ? .approved : .denied)
            XCTAssertNil(approval.details)
            XCTAssertEqual(fixture.decisions.map(\.method), [.post])
            XCTAssertEqual(fixture.authenticated, [false, true, true])
            guard case .json(let body) = fixture.decisions.first?.body else { return XCTFail("missing decision") }
            let data = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
            XCTAssertEqual(Set(data.keys), ["decision_id", "approve", "expected_revision", "request_digest", "review_handle"])
            XCTAssertEqual(data["approve"] as? Bool, approve)
            XCTAssertEqual(data["expected_revision"] as? String, "1")
            XCTAssertEqual(data["request_digest"] as? String, fixture.digest)
            XCTAssertEqual(data["review_handle"] as? String, fixture.handle)
            let uuid = try XCTUnwrap(data["decision_id"] as? String).replacingOccurrences(of: "-", with: "")
            XCTAssertEqual(UInt64(uuid.prefix(12), radix: 16), 1_800_000_000_000)
            XCTAssertTrue(uuid.dropFirst(12).hasPrefix("7"))
            XCTAssertTrue("89ab".contains(try XCTUnwrap(uuid.dropFirst(16).first)))
        }
    }

    func testNoRequestBeforeInputAndAuthorityAndNoReviewForForeignServer() async throws {
        let fixture = TVFixture()
        let foreign = TVFixture()
        XCTAssertThrowsError(try fixture.make(XCTUnwrap(NativeTVLink(foreign.link))))
        let model = try fixture.make()
        model.requestReview("O0")
        XCTAssertTrue(fixture.requests.isEmpty)
        fixture.serverID = foreign.grant.serverID.deviceWireID
        model.requestReview(fixture.code)
        await settled(model)
        XCTAssertEqual(model.failure, .wrongServer)
        XCTAssertEqual(fixture.authenticated, [false])
        XCTAssertEqual(fixture.nameCalls, 0)
        fixture.deviceGrant = nil
        model.requestReview(fixture.code)
        XCTAssertEqual(model.step, .closed)
        XCTAssertThrowsError(try fixture.make())
        XCTAssertEqual(fixture.requests.count, 1)
    }

    func testCrossedAccountDirtyDeviceNameAndRevokedGrantDoNotApprove() async throws {
        let fixture = TVFixture()
        let model = try fixture.make()
        fixture.owner = UUID().deviceWireID
        model.requestReview(fixture.code)
        await settled(model)
        XCTAssertEqual(model.failure, .invalidResponse)
        XCTAssertNil(model.details)
        fixture.owner = nil
        for label in ["Bad\u{202E}name", " \u{200B}\u{FEFF}", "TV\u{2028}Second line"] {
            fixture.deviceName = label
            model.requestReview(fixture.code)
            await settled(model)
            XCTAssertEqual(model.failure, .invalidResponse)
            XCTAssertNil(model.details)
        }
        fixture.deviceName = "TV"
        model.requestReview(fixture.code)
        await settled(model)
        XCTAssertEqual(model.step, .review)
        fixture.deviceGrant = TVFixture().grant
        model.decide(approve: true)
        XCTAssertEqual(model.step, .closed)
        XCTAssertTrue(fixture.decisions.isEmpty)
        XCTAssertNil(model.details)
    }

    func testLostAcknowledgementAllowsReadbackOnlyAndRejectsConflictingStatuses() async throws {
        let fixture = TVFixture()
        let model = try fixture.make()
        model.requestReview(fixture.code)
        await settled(model)
        fixture.decisionError = NativeResponse(status: 502)
        model.decide(approve: true)
        await settled(model)
        XCTAssertEqual(model.step, .unknown)
        model.decide(approve: false)
        model.checkDecision()
        model.requestReview(fixture.code)
        XCTAssertEqual(fixture.decisions.map(\.method), [.post])
        fixture.decisionError = nil
        for (revision, state, challenge) in [("1", "approved", fixture.id), ("02", "approved", fixture.id),
                                              ("0", "approved", fixture.id), ("2", "denied", fixture.id),
                                              ("2", "approved", UUID().deviceWireID), ("2", "pending", fixture.id)] {
            fixture.revision = revision
            fixture.decisionID = challenge
            fixture.decisionState = state
            fixture.now = fixture.now.advanced(by: .seconds(5))
            model.checkDecision()
            await settled(model)
            XCTAssertEqual(model.step, .unknown)
        }
        fixture.revision = "3"
        fixture.decisionState = "approved"
        fixture.now = fixture.now.advanced(by: .seconds(5))
        model.checkDecision()
        await settled(model)
        XCTAssertEqual(model.step, .approved)
        XCTAssertEqual(fixture.decisions.map(\.method), [.post] + Array(repeating: .get, count: 7))
        XCTAssertTrue(fixture.decisions.dropFirst().allSatisfy { $0.body == nil })
    }

    func testRateLimitAndTrustRefusalCannotBeBypassedByRepeatedSubmission() async throws {
        let fixture = TVFixture()
        let model = try fixture.make()
        fixture.reviewError = NativeResponse(status: 429, headers: ["Retry-After": "12"], body: Data(#"{"error":"rate_limited"}"#.utf8))
        model.requestReview(fixture.code)
        await settled(model)
        XCTAssertEqual(model.retrySeconds, 12)
        model.requestReview(fixture.code)
        XCTAssertEqual(fixture.requests.count, 2)
        fixture.now = fixture.now.advanced(by: .seconds(12))
        fixture.reviewError = nil
        model.requestReview(fixture.code)
        await settled(model)
        fixture.decisionError = NativeResponse(status: 403, body: Data(#"{"error":"authorization_denied"}"#.utf8))
        model.decide(approve: true)
        await settled(model)
        XCTAssertEqual(model.step, .ended)
        XCTAssertEqual(model.failure, .denied)
        model.checkDecision()
        model.decide(approve: false)
        XCTAssertEqual(fixture.decisions.count, 1)
    }

    func testReauthenticationOnSamePhoneFencesEveryTVReply() async throws {
        enum Phase { case capabilities, decision, readback }
        for phase in [Phase.capabilities, .decision, .readback] {
            let fixture = TVFixture()
            let model = try fixture.make()
            fixture.hold = phase == .capabilities
            model.requestReview(fixture.code)
            if phase != .capabilities {
                await settled(model)
                fixture.hold = phase == .decision
                if phase == .readback { fixture.decisionError = NativeResponse(status: 502) }
                model.decide(approve: true)
                if phase == .readback {
                    await settled(model)
                    fixture.now = fixture.now.advanced(by: .seconds(5))
                    fixture.hold = true
                    fixture.decisionError = nil
                    model.checkDecision()
                }
            }
            for _ in 0..<200 where fixture.suspended == nil { await Task.yield() }
            let pending = try XCTUnwrap(fixture.suspended)
            let grant = fixture.grant
            fixture.deviceGrant = NativeDeviceGrant(server: grant.server, serverID: grant.serverID,
                account: grant.account, deviceSessionID: grant.deviceSessionID, deviceID: grant.deviceID,
                sessionID: UUID(), operation: UUID(), epoch: grant.epoch + 1, policyRevision: grant.policyRevision)
            pending.resume()
            fixture.suspended = nil
            await settled(model)
            XCTAssertEqual(model.step, .closed)
            XCTAssertNil(model.details)
            XCTAssertNil(model.suggestedCode)
            model.requestReview(fixture.code)
            model.decide(approve: true)
            model.checkDecision()
            switch phase {
            case .capabilities:
                XCTAssertEqual(fixture.requests.count, 1)
                XCTAssertEqual(fixture.nameCalls, 0)
            case .decision: XCTAssertEqual(fixture.decisions.map(\.method), [.post])
            case .readback: XCTAssertEqual(fixture.decisions.map(\.method), [.post, .get])
            }
        }
    }

    func testLateRefusalCannotOverrideExpiryBeforeTheNextUITick() async throws {
        let fixture = TVFixture()
        let model = try fixture.make()
        model.requestReview(fixture.code)
        await settled(model)
        XCTAssertEqual(model.step, .review)
        fixture.hold = true
        fixture.decisionError = NativeResponse(status: 401)
        model.decide(approve: true)
        for _ in 0..<200 where fixture.suspended == nil { await Task.yield() }
        let pending = try XCTUnwrap(fixture.suspended)
        fixture.now = fixture.now.advanced(by: .seconds(fixture.ttl))
        pending.resume()
        fixture.suspended = nil
        await settled(model)
        XCTAssertEqual(model.step, .unconfirmed)
        XCTAssertNil(model.failure)
        XCTAssertNil(model.details)
        model.checkDecision()
        model.decide(approve: true)
        XCTAssertEqual(fixture.decisions.map(\.method), [.post])
    }

    func testDeadlineCapsServerLeaseAndCancellationFencesLateReply() async throws {
        let fixture = TVFixture()
        fixture.ttl = 500
        let model = try fixture.make()
        model.requestReview(fixture.code)
        await settled(model)
        XCTAssertEqual(model.remainingSeconds, 120)
        fixture.now = fixture.now.advanced(by: .seconds(120))
        model.decide(approve: true)
        XCTAssertEqual(model.step, .expired)
        XCTAssertTrue(fixture.decisions.isEmpty)
        for cancel in [true, false] {
            let active = try fixture.make()
            fixture.hold = false
            active.requestReview(fixture.code)
            await settled(active)
            fixture.hold = true
            active.decide(approve: true)
            for _ in 0..<200 where fixture.suspended == nil { await Task.yield() }
            XCTAssertNotNil(fixture.suspended)
            if cancel { active.cancel() }
            else {
                fixture.now = fixture.now.advanced(by: .seconds(121))
                active.tick()
            }
            fixture.suspended?.resume()
            fixture.suspended = nil
            for _ in 0..<5 { await Task.yield() }
            XCTAssertEqual(active.step, cancel ? .closed : .unconfirmed)
            XCTAssertNil(active.details)
        }
    }
}
