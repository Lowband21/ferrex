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

    func testDeviceLoginAnswerBecomesADeviceBoundRecordThatRoundTrips() throws {
        let login = try NativeSessionCredential(deviceLogin: answer())
        XCTAssertEqual(login.access, "fixture-access")
        XCTAssertEqual(login.refresh, "fixture-refresh")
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
            try answer(["refresh_token": nil]),
            try answer(["expires_in": 0]),
            Data("not json".utf8),
            passwordOnlyRecord(),
        ]
        for (index, data) in refused.enumerated() {
            XCTAssertThrowsError(try NativeSessionCredential(deviceLogin: data), "answer \(index) signed in")
        }
    }

    func testRefreshMustKeepTheAccountAndTheDeviceSession() throws {
        let login = try NativeSessionCredential(deviceLogin: answer())
        let rotated = try NativeSessionCredential(refreshed: answer(["access_token": "next", "session_id": UUID().uuidString]),
                                                  replacing: login)
        XCTAssertEqual(rotated.access, "next")
        XCTAssertEqual(rotated.deviceSession, login.deviceSession)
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
