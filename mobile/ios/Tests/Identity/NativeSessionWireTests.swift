import FlatBuffers
import Foundation
import XCTest
@testable import FerrexFoundation

final class NativeSessionWireTests: XCTestCase {
    private let account = "00010203-0405-0607-0809-0a0b0c0d0e0f"
    private let session = "11111111-2222-4333-8444-555555555555"
    private let device = "66666666-7777-4888-9999-aaaaaaaaaaaa"

    /// The server's JSON token answer, with `changes` applied (`NSNull()` for
    /// an explicit null, `nil` to leave a key out).
    private func answer(status: String = "success", _ changes: [String: Any?] = [:]) throws -> Data {
        var token: [String: Any] = [
            "access_token": "fixture-access", "session_token": "fixture-access", "refresh_token": "fixture-refresh",
            "expires_in": 86_400, "session_id": session, "device_session_id": device,
            "user_id": account.uppercased(), "scope": "full", "requires_pin_setup": true,
        ]
        for (key, value) in changes { token[key] = value }
        let envelope: [String: Any] = ["status": status, "data": token]
        return try JSONSerialization.data(withJSONObject: envelope)
    }

    /// A version 1 vault record: the raw FlatBuffer AuthToken of password login.
    private func passwordOnlyRecord() -> Data {
        var builder = FlatBufferBuilder(initialSize: 256)
        let access = builder.create(string: "fixture-access")
        let refresh = builder.create(string: "fixture-refresh")
        let id = ferrex_ids_Uuid(b0: 0, b1: 1, b2: 2, b3: 3, b4: 4, b5: 5, b6: 6, b7: 7,
                                b8: 8, b9: 9, b10: 10, b11: 11, b12: 12, b13: 13, b14: 14, b15: 15)
        let root = ferrex_auth_AuthToken.createAuthToken(&builder, accessTokenOffset: access, refreshTokenOffset: refresh,
                                                       expiresIn: 300, sessionId: id, userId: id, scope: .full)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    func testAuthenticationAndTransportDumpsCannotRevealWireFields() throws {
        let secret = "private-http://[fd12::12]/viewer@example.invalid"
        let info = DeviceLoginWire.DeviceInfo(device_id: device, device_name: secret, platform: "ios", app_version: "1")
        let password = DeviceLoginWire(username: secret, password: secret, device_info: info,
                                       remember_device: true, device_public_key: secret, device_key_alg: "ed25519")
        let refresh = RefreshWire(refresh_token: secret)
        let challenge = NativePINChallenge.Login(challenge_id: session, nonce: secret, pin_salt: secret, expires_in_secs: 10)
        let proof = NativePINAnswer(device_id: device, challenge_id: session, client_proof: secret, device_signature: secret)
        let code = try XCTUnwrap(NativeTVCode("ABCD2345"))
        let query = NativeRequest.QueryItem("name", secret)
        let headers = ["X-Fixture": secret]
        // These are also passed around separately from their parent envelopes.
        let client = NativeClientIdentity(keychainService: secret, selectionKey: secret, deviceName: secret,
                                          capabilities: NativeClientIdentity.phoneCapabilities)
        let access = NativeAccessWire.Snapshot(account_id: account, server_id: device, policy_revision: 1,
                                               corpus_revision: 1, permitted_library_ids: [secret],
                                               verified_at: "start", expires_at: "end")
        let lease = NativeAccessWire.Lease(version: 2, request_nonce: secret, server_now: "now")
        let operation = NativeEnrollmentStatus.Operation(challenge_id: session, purpose: .verify,
                                                          state: .pending, expires_at: "end")
        let capabilities = TVCapabilitiesWire(protocol_version: 1, enabled: true, server_id: device,
                                               proof_format: "ferrex-tv-proof-v1", key_algorithm: "ed25519",
                                               challenge_ttl_seconds: 300, poll_interval_seconds: 5, native_client_verified: false)
        let status = TVStatusWire(challenge_id: session, revision: "1", state: .pending, expires_at: "end",
                                  recovery_until: nil, poll_interval_seconds: 5)
        let values: [Any] = [
            client, access, lease, operation, capabilities, status,
            password, info, refresh, challenge, proof, code, try NativeSessionCredential(deviceLogin: answer()),
            NativeSessionState.signedOut(server: secret, reason: .signedOut), query,
            NativeRequest(path: secret, query: [query], headers: headers),
            NativeResponse(status: 200, headers: headers, body: Data(secret.utf8)),
            NativeWebSocketRequest(path: secret, query: [query], headers: headers), NativeWebSocketMessage.text(secret),
        ]
        for value in values {
            var log = ""
            print(value, to: &log)
            debugPrint(value, to: &log)
            dump([value], to: &log)
            for forbidden in [secret, session, device, account, "fixture-access", "fixture-refresh", code.value] {
                XCTAssertFalse(log.contains(forbidden), "Private fields in \(type(of: value))")
            }
        }
        // The server still needs the actual values in the JSON request.
        func body(_ payload: some Encodable) throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(payload)) as? [String: Any])
        }
        XCTAssertTrue(try body(password)["password"] as? String == secret)
        XCTAssertTrue(try body(refresh)["refresh_token"] as? String == secret)
        XCTAssertTrue(try body(proof)["client_proof"] as? String == secret)
    }

    func testDeviceLoginAnswerBecomesADeviceBoundRecordThatRoundTrips() throws {
        let login = try NativeSessionCredential(deviceLogin: answer())
        XCTAssertEqual(login.access, "fixture-access")
        XCTAssertEqual(login.refresh, "fixture-refresh")
        XCTAssertEqual(String(reflecting: login), "NativeSessionCredential(redacted)")
        XCTAssertEqual(login.account, account, "accounts are canonical lowercased UUIDs")
        XCTAssertEqual(login.session, UUID(uuidString: session))
        XCTAssertEqual(login.deviceSession, UUID(uuidString: device))
        let stored = try login.encoded()
        XCTAssertEqual(try NativeSessionCredential(stored), login)
        XCTAssertEqual(try NativeSessionCredential.stored(stored), .deviceBound(login))
        struct Peek: Decodable { let version: Int; let device_session_id: String }
        let record = try JSONDecoder().decode(Peek.self, from: stored)
        XCTAssertEqual(record.version, 2)
        XCTAssertEqual(record.device_session_id, device)
    }

    func testLegacyDeviceRecordHasStableLoginIdentityWithoutExposingTheRotatingSession() throws {
        let record = try NativeSessionCredential(deviceLogin: answer()).encoded()
        var old = try XCTUnwrap(JSONSerialization.jsonObject(with: record) as? [String: Any])
        old.removeValue(forKey: "login_generation")
        old["session_id"] = "abcd0000-aaaa-4aaa-8aaa-00000000ffff"
        let bytes = try JSONSerialization.data(withJSONObject: old)
        let login = try NativeSessionCredential(bytes)
        XCTAssertNotEqual(login.loginGeneration, login.session)
        XCTAssertEqual(login.loginGeneration, UUID(uuidString: "b9647e6f-a0b8-98bb-3d3a-ac5bcda079fa"))
        XCTAssertEqual(try NativeSessionCredential(bytes).loginGeneration, login.loginGeneration)
        let updated = try NativeSessionCredential(refreshed: answer(["session_id": UUID().uuidString]), replacing: login)
        XCTAssertEqual(try NativeSessionCredential(updated.encoded()).loginGeneration, login.loginGeneration)
    }

    func testOnlyACompleteFullScopeDeviceBoundAnswerSignsIn() throws {
        let refused: [Data] = [
            try answer(status: "error"),
            try answer(["scope": "playback"]),
            try answer(["scope": nil]),
            try answer(["device_session_id": nil]),
            try answer(["device_session_id": NSNull()]),
            try answer(["user_id": nil]),
            try answer(["session_id": nil]),
            try answer(["access_token": ""]),
            try answer(["access_token": "fixture\r\nline"]),
            try answer(["refresh_token": " "]),
            try answer(["user_id": "00000000-0000-0000-0000-000000000000"]),
            try answer(["session_id": "00000000-0000-0000-0000-000000000000"]),
            try answer(["device_session_id": "00000000-0000-0000-0000-000000000000"]),
            try answer(["refresh_token": nil]),
            try answer(["expires_in": 0]),
            Data("not json".utf8),
            passwordOnlyRecord(),
        ]
        for (index, data) in refused.enumerated() {
            XCTAssertThrowsError(try NativeSessionCredential(deviceLogin: data), "answer \(index) signed in")
        }
    }

    func testPINScopeRequiresTheEnrolledAccountAndDeviceAndSurvivesRotationAndRestore() throws {
        let user = try XCTUnwrap(UUID(uuidString: account))
        let phone = try XCTUnwrap(UUID(uuidString: device))
        let server = UUID()
        let pinAnswer = try answer(["scope": "playback"])
        let login = try NativeSessionCredential(pinLogin: pinAnswer, account: user, deviceSession: phone, serverID: server)
        let restored = try NativeSessionCredential(login.encoded())
        XCTAssertEqual(restored, login)
        XCTAssertEqual(restored.scope, .playback)
        XCTAssertEqual(restored.pinServerID, server)
        let rotated = try NativeSessionCredential(refreshed: answer(["scope": "playback", "session_id": UUID().uuidString]),
                                                  replacing: restored)
        XCTAssertEqual(rotated.scope, .playback)
        XCTAssertEqual(rotated.pinServerID, server)
        XCTAssertEqual(rotated.loginGeneration, login.loginGeneration)
        XCTAssertEqual(try NativeSessionCredential(rotated.encoded()), rotated)
        let next = try NativeSessionCredential(pinLogin: pinAnswer, account: user, deviceSession: phone, serverID: server)
        XCTAssertNotEqual(next.loginGeneration, login.loginGeneration)
        XCTAssertThrowsError(try NativeSessionCredential(refreshed: answer(), replacing: login))
        XCTAssertThrowsError(try NativeSessionCredential(refreshed: pinAnswer, replacing: NativeSessionCredential(deviceLogin: answer())))
        XCTAssertThrowsError(try NativeSessionCredential(pinLogin: answer(), account: user, deviceSession: phone, serverID: server))
        XCTAssertThrowsError(try NativeSessionCredential(pinLogin: pinAnswer, account: UUID(), deviceSession: phone, serverID: server))
        XCTAssertThrowsError(try NativeSessionCredential(pinLogin: pinAnswer, account: user, deviceSession: UUID(), serverID: server))
        var wire = try XCTUnwrap(JSONSerialization.jsonObject(with: login.encoded()) as? [String: Any])
        wire["login_generation"] = "00000000-0000-0000-0000-000000000000"
        XCTAssertThrowsError(try NativeSessionCredential(JSONSerialization.data(withJSONObject: wire)))
        wire["login_generation"] = nil
        let oldPIN = try NativeSessionCredential(JSONSerialization.data(withJSONObject: wire))
        XCTAssertEqual(oldPIN.scope, .playback)
        XCTAssertEqual(oldPIN.pinServerID, server)
        XCTAssertEqual(try NativeSessionCredential(refreshed: pinAnswer, replacing: oldPIN).loginGeneration,
                       oldPIN.loginGeneration)
        for field in ["scope", "pin_server_id"] {
            var missing = wire
            missing[field] = nil
            XCTAssertThrowsError(try NativeSessionCredential(JSONSerialization.data(withJSONObject: missing)))
        }
        wire["version"] = 2
        XCTAssertThrowsError(try NativeSessionCredential(JSONSerialization.data(withJSONObject: wire)))
    }

    func testViewingPolicyIsMethodSpecificAndDefaultsToDeny() {
        let id = account
        let allowed: [NativeRequest] = [
            .init(path: "api/v1/story/source/\(id)"),
            .init(path: "api/v1/story/reels/\(id)"),
            .init(.post, path: "api/v1/story/coverage"),
            .init(.post, path: "api/v1/story/context", body: .json(Data(#"{"mode":"callback","offset":0}"#.utf8))),
            .init(.post, path: "api/v1/story/preview", body: .json(Data(#"{"mode":"recent"}"#.utf8))),
            .init(.post, path: "api/v1/story/preview"),
            .init(.post, path: "api/v1/story/together"),
            .init(.post, path: "api/v1/story/threads"),
            .init(path: "api/v1/catalog/libraries"),
            .init(path: "api/v1/catalog/\(id)/\(id)/artwork/cover/1"),
            .init(path: "api/v1/catalog/\(id)/\(id)/\(id)/\(id)/\(id)/7/39"),
            .init(.post, path: "api/v1/catalog/open"),
            .init(.post, path: "api/v1/catalog/position"),
            .init(path: "api/v1/users/me/content-access"),
            .init(path: "api/v1/users/me/look"),
            .init(path: "api/v1/users/me/look/pictures/3f0c9d2be1a84756a0b1c2d3e4f50617"),
            .init(path: "api/v1/stream/\(id)/ticket"),
            .init(.post, path: "api/v1/stream/\(id)/playback", body: .json(Data(#"{"pick":"\#(id)","together":true}"#.utf8))),
            .init(.post, path: "/api/v1/media/references:resolve"),
            .init(.post, path: "/api/v1/discovery/connections"),
            .init(.post, path: "api/v1/libraries/\(id)/series-bundles:sync"),
            .init(.post, path: "api/v1/watch/movies/\(id)/watched"),
            .init(.get, path: "api/v1/media/\(id)/progress"),
            .init(.delete, path: "api/v1/watch/progress/\(id)"),
            .init(.put, path: "api/v1/users/me/preferences", body: .json(Data(#"{"subtitle_mode":"auto"}"#.utf8))),
        ]
        for item in allowed { XCTAssertTrue(NativeViewingPolicy.permits(item)) }
        let forbidden: [NativeRequest] = [
            .init(path: "api/v1/story/source/not-an-id"),
            .init(.put, path: "api/v1/story/settings"),
            .init(.get, path: "api/v1/story/edits"),
            .init(.get, path: "api/v1/story/edits/\(id)/scenes"),
            .init(.get, path: "api/v1/story/together"),
            .init(.get, path: "api/v1/story/threads"),
            .init(.get, path: "api/v1/story/context"),
            .init(.post, path: "api/v1/story/context", body: .json(Data(#"{"mode":"callback","offset":1}"#.utf8))),
            .init(.post, path: "api/v1/story/context", body: .json(Data(#"{"mode":"callback","include_earlier":true}"#.utf8))),
            .init(.post, path: "api/v1/story/threads", body: .json(Data(#"{"mode":"thread","include_earlier":true}"#.utf8))),
            .init(.post, path: "api/v1/story/preview", body: .json(Data(#"{"mode":"recap","include_earlier":true}"#.utf8))),
            .init(.post, path: "api/v1/story/preview", body: .json(Data(#"{"mode":"movie_so_far"}"#.utf8))),
            .init(.post, path: "api/v1/story/reels/\(id)"),
            .init(.post, path: "api/v1/catalog/libraries"),
            .init(.post, path: "api/v1/discovery/interests"),
            .init(.get, path: "api/v1/discovery/connections"),
            .init(.post, path: "api/v1/catalog/libraries/\(id)/scan"),
            .init(.put, path: "api/v1/catalog/membership"),
            .init(.get, path: "api/v1/catalog/\(id)/\(id)/artwork/%2f/1"),
            .init(.get, path: "api/v1/catalog/\(id)/\(id)/\(id)/\(id)/\(id)/../1"),
            .init(path: "api/v1/admin/users"), .init(path: "api/v1/auth/device/list"),
            .init(.post, path: "api/v1/auth/tv/review"), .init(.post, path: "api/v1/auth/device/enrollment"),
            .init(.patch, path: "api/v1/users/me"), .init(.delete, path: "api/v1/libraries/\(id)"),
            .init(.put, path: "api/v1/users/me/look", body: .json(Data(#"{"wallpaper":7}"#.utf8))),
            .init(path: "api/v1/users/me/look/pictures"), .init(path: "api/v1/users/me/look/pictures/%2f"),
            .init(.post, path: "api/v1/libraries/\(id)/scans:start"),
            .init(.post, path: "api/v1/watch/viewings"),
            .init(.post, path: "api/v1/watch/viewings/\(id)/observations"),
            .init(.post, path: "api/v1/watch/global/query"),
            .init(.post, path: "api/v1/watch/commands"),
            .init(.get, path: "api/v1/collections/authoring-operations/\(id)"),
            .init(.post, path: "api/v1/collections/authoring-operations/\(id)/resolve"),
            .init(.patch, path: "api/v1/auth/device/list"),
            .init(.put, path: "api/v1/users/me/preferences", body: .json(Data(#"{"subtitle_mode":"auto","other":"x"}"#.utf8))),
            .init(.post, path: "api/v1/collections/\(id)/edits"), .init(path: "api/v1/libraries/admin"),
            .init(path: "api/v1/stream/../ticket"), .init(path: "api/v1/images/blob/%2f"), .init(path: "api/v1/future"),
        ]
        for item in forbidden { XCTAssertFalse(NativeViewingPolicy.permits(item)) }
    }

    func testRefreshMustKeepTheAccountAndTheDeviceSession() throws {
        let login = try NativeSessionCredential(deviceLogin: answer())
        let rotated = try NativeSessionCredential(refreshed: answer(["access_token": "next", "session_id": UUID().uuidString]),
                                                  replacing: login)
        XCTAssertEqual(rotated.access, "next")
        XCTAssertEqual(rotated.deviceSession, login.deviceSession)
        XCTAssertEqual(rotated.loginGeneration, login.loginGeneration)
        XCTAssertEqual(try NativeSessionCredential(rotated.encoded()).loginGeneration, login.loginGeneration)
        XCTAssertNotEqual(try NativeSessionCredential(deviceLogin: answer()).loginGeneration, login.loginGeneration)
        XCTAssertNotEqual(rotated.session, login.session)
        XCTAssertThrowsError(try NativeSessionCredential(refreshed: answer(["device_session_id": UUID().uuidString]),
                                                         replacing: login)) {
            XCTAssertEqual($0 as? NativeSessionWireError, .bindingChanged)
        }
        XCTAssertThrowsError(try NativeSessionCredential(refreshed: answer(["user_id": UUID().uuidString]),
                                                         replacing: login)) {
            XCTAssertEqual($0 as? NativeSessionWireError, .bindingChanged)
        }
        XCTAssertThrowsError(try NativeSessionCredential(refreshed: answer(["device_session_id": nil]), replacing: login))
    }

    func testPasswordOnlyRecordIsRecognisedButNeverUsedAndOtherBytesAreCorrupt() throws {
        XCTAssertEqual(try NativeSessionCredential.stored(passwordOnlyRecord()), .passwordOnly)
        XCTAssertThrowsError(try NativeSessionCredential(passwordOnlyRecord())) {
            XCTAssertEqual($0 as? NativeSessionWireError, .passwordOnly)
        }
        let valid = try XCTUnwrap(JSONSerialization.jsonObject(with: NativeSessionCredential(deviceLogin: answer()).encoded())
            as? [String: Any])
        var corrupt: [Data] = [Data(), Data([0xff])]
        let mutations: [(String, Any)] = [("version", 3), ("format", "other"), ("account_id", account.uppercased()),
                                          ("device_session_id", "not-a-uuid"), ("access_token", "")]
        for (key, value) in mutations {
            var record = valid
            record[key] = value
            corrupt.append(try JSONSerialization.data(withJSONObject: record))
        }
        for (index, bytes) in corrupt.enumerated() {
            XCTAssertThrowsError(try NativeSessionCredential.stored(bytes), "record \(index) was readable") {
                XCTAssertEqual($0 as? SessionVault.Failure, .corrupt)
            }
        }
    }
}
