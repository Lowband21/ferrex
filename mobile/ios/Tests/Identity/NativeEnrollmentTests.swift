import Foundation
import XCTest
@testable import FerrexFoundation

struct EnrollmentFixture {
    var grant = NativeDeviceGrant(server: "fixture", serverID: UUID(), account: UUID(), deviceSessionID: UUID(),
                                  deviceID: UUID(), sessionID: UUID(), operation: UUID(), epoch: 7, policyRevision: 2)
    let challenge = UUID()
    let nonce = Data(repeating: 5, count: 80).base64EncodedString()
    let salt = Data(0..<16).base64EncodedString()
    var expires = Date().addingTimeInterval(90).ISO8601Format(Date.ISO8601FormatStyle(includingFractionalSeconds: true))

    func status(_ outcome: String? = nil, existing: Bool = false, trusted: Bool = false) -> [String: Any] {
        var value: [String: Any] = [
            "server_id": grant.serverID.deviceWireID, "session_id": grant.sessionID.deviceWireID,
            "user_id": grant.account.deviceWireID, "device_id": grant.deviceSessionID.deviceWireID,
            "account_has_pin": existing || trusted, "trusted": trusted, "remaining_attempts": 3,
            "pin_policy": ["min_length": 4, "max_length": 8, "require_numeric": true,
                           "reject_repeated_digits": true, "max_consecutive_identical": 2, "reject_sequential_digits": true],
        ]
        if let outcome {
            value["operation"] = ["state": outcome, "purpose": existing ? "verify_existing" : "create_if_absent",
                                  "expires_at": expires, "challenge_id": challenge.deviceWireID]
        }
        return value
    }

    func issue(_ status: [String: Any]) -> [String: Any] {
        ["challenge_id": challenge.deviceWireID, "nonce": nonce, "pin_salt": salt, "expires_at": expires, "status": status]
    }
}

final class NativeEnrollmentTests: XCTestCase {
    private func decode<T: Decodable>(_ value: [String: Any], as type: T.Type) throws -> T {
        try JSONDecoder().decode(type, from: JSONSerialization.data(withJSONObject: value))
    }

    func testOnlyCompleteServerInstantsCanSetEnrollmentOrTVDeadlines() throws {
        let date = try XCTUnwrap(nativeServerDate("2024-02-29T19:00:00Z"))
        XCTAssertEqual(nativeServerDate("2024-02-29T20:00:00.000000+01:00"), date)
        XCTAssertNotNil(nativeServerDate("2024-02-29T19:00:00.123456789Z"))
        for malformed in ["2024-02-29T19:00:00Z next", "2024-02-29T19:00:00", "2023-02-29T19:00:00Z",
                          "2024-04-31T19:00:00Z", "2024-02-29T25:00:00Z", "2024-02-29T19:00:60Z",
                          "2024-02-29T19:00:00+25:00", "2024-02-29T19:00:00.1234567890Z"] {
            XCTAssertNil(nativeServerDate(malformed))
        }
    }

    func testCreationCannotTurnIntoAnOverwriteAndUsesExactGrant() throws {
        let fixture = EnrollmentFixture()
        let status = try decode(fixture.status(), as: NativeEnrollmentStatus.self)
        try status.validate(fixture.grant, receipt: nil)
        XCTAssertThrowsError(try status.validateEntry("1234", confirmation: "1234"))
        XCTAssertThrowsError(try status.validateEntry("2580", confirmation: "7140"))
        try status.validateEntry("2580", confirmation: "2580")
        let old = try decode(fixture.status(existing: true), as: NativeEnrollmentStatus.self)
        try old.validateEntry("1234", confirmation: "")
        for key in ["server_id", "user_id", "session_id", "device_id"] {
            var wrong = fixture.status()
            wrong[key] = UUID().deviceWireID
            let foreign = try decode(wrong, as: NativeEnrollmentStatus.self)
            XCTAssertThrowsError(try foreign.validate(fixture.grant, receipt: nil))
        }
        let create = fixture.issue(fixture.status("pending"))
        let challenge = try decode(create, as: NativeEnrollmentChallenge.self)
        XCTAssertThrowsError(try challenge.validate(fixture.grant, previous: old, started: .now))
        XCTAssertThrowsError(try challenge.validate(fixture.grant, previous: status, started: .now.advanced(by: .seconds(-121))))
        XCTAssertThrowsError(try challenge.validate(fixture.grant, previous: status, started: .now, now: .distantFuture))
        let (proof, receipt) = try challenge.validate(fixture.grant, previous: status, started: .now)
        XCTAssertEqual(proof.id, fixture.challenge)
        XCTAssertEqual(receipt.purpose, .create)
        XCTAssertEqual(receipt.device, fixture.grant.deviceSessionID)
        XCTAssertNotEqual(receipt.device, fixture.grant.deviceID)
        let saved = try JSONEncoder().encode(receipt)
        let keys = try XCTUnwrap(JSONSerialization.jsonObject(with: saved) as? [String: String])
        XCTAssertEqual(Set(keys.keys), ["session", "server", "account", "device", "localDevice", "challenge", "purpose"])
        let restored = try JSONDecoder().decode(NativeEnrollmentReceipt.self, from: saved)
        let result = try decode(fixture.status("succeeded", trusted: true), as: NativeEnrollmentStatus.self)
        try result.validate(fixture.grant, receipt: restored)
        XCTAssertThrowsError(try result.validate(fixture.grant, receipt: nil))
        XCTAssertThrowsError(try result.validate(fixture.grant, receipt: .init(grant: fixture.grant, challenge: UUID(), purpose: .create)))
        XCTAssertThrowsError(try result.validate(fixture.grant, receipt: .init(grant: fixture.grant, challenge: fixture.challenge, purpose: .verify)))
        XCTAssertFalse(restored.matches(EnrollmentFixture().grant))
    }

    func testExpiredProofNeedsReadbackEvenWhenItsDelayedReplySaysSucceeded() throws {
        let fixture = EnrollmentFixture()
        let initial = try decode(fixture.status(), as: NativeEnrollmentStatus.self)
        let issued = try decode(fixture.issue(fixture.status("pending")), as: NativeEnrollmentChallenge.self)
        let (challenge, receipt) = try issued.validate(fixture.grant, previous: initial, started: .now)
        let result = try decode(fixture.status("succeeded", trusted: true), as: NativeEnrollmentStatus.self)
        try result.validateSubmission(fixture.grant, receipt: receipt, challenge: challenge,
                                      receivedAt: challenge.deadline.advanced(by: .milliseconds(-1)))
        for arrival in [challenge.deadline, challenge.deadline.advanced(by: .seconds(10))] {
            XCTAssertThrowsError(try result.validateSubmission(fixture.grant, receipt: receipt,
                                                               challenge: challenge, receivedAt: arrival)) {
                XCTAssertEqual($0 as? NativePINFailure, .expired)
            }
        }
        // Only the separate status read can clear a late submission's receipt.
        try result.validate(fixture.grant, receipt: receipt)
        let other = EnrollmentFixture(grant: fixture.grant)
        let otherIssued = try decode(other.issue(other.status("pending")), as: NativeEnrollmentChallenge.self)
        let (different, _) = try otherIssued.validate(fixture.grant, previous: initial, started: .now)
        XCTAssertThrowsError(try result.validateSubmission(fixture.grant, receipt: receipt, challenge: different))
    }

    func testRefuseMalformedLocksAndChangesBetweenStatusAndChallenge() throws {
        let fixture = EnrollmentFixture()
        let status = try decode(fixture.status(), as: NativeEnrollmentStatus.self)
        for (key, value) in [("locked_until", "bad" as Any), ("locked_until", fixture.expires),
                             ("remaining_attempts", 0), ("user_id", UUID().deviceWireID)] {
            var pending = fixture.status("pending")
            pending[key] = value
            let issued = try decode(fixture.issue(pending), as: NativeEnrollmentChallenge.self)
            XCTAssertThrowsError(try issued.validate(fixture.grant, previous: status, started: .now))
        }
        XCTAssertNotNil(nativeServerDate("2026-02-01T03:04:05.123456Z"))
        XCTAssertNotNil(nativeServerDate("2026-02-01T03:04:05Z"))
        XCTAssertNil(nativeServerDate("03:04:05Z"))
    }
}
