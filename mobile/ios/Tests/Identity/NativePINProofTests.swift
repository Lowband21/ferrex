import Foundation
import XCTest
@testable import FerrexFoundation

final class NativePINProofTests: XCTestCase {
    private let salt = Data(0..<16).base64EncodedString()
    private let nonce = Data(repeating: 1, count: 32).base64EncodedString()
    private let id = "00000000-0000-0000-0000-000000000001"

    func testBridgeMatchesAndroidPHCAndWillNotUseAnExpiredChallenge() async throws {
        let login = NativePINChallenge.Login(challenge_id: id, nonce: nonce, pin_salt: salt, expires_in_secs: 120)
        let challenge = try NativePINChallenge(login, started: .now)
        let proof = try await NativePINProof.shared.derive("2580", for: challenge)
        XCTAssertEqual(proof, "$argon2id$v=19$m=65536,t=3,p=1$AAECAwQFBgcICQoLDA0ODw$8YYMWPSVmHpyJ5RaMSrYPXIgwcO4NdiXmZYwkNdjjys")
        XCTAssertThrowsError(try NativePINChallenge(login, started: .now.advanced(by: .seconds(-121)))) {
            XCTAssertEqual($0 as? NativePINFailure, .expired)
        }
    }

    func testChallengeRefusesInvalidEncodingAndUnboundedLeases() {
        for value in [
            NativePINChallenge.Login(challenge_id: id, nonce: nonce, pin_salt: salt, expires_in_secs: 0),
            .init(challenge_id: id, nonce: nonce, pin_salt: salt, expires_in_secs: 121),
            .init(challenge_id: id, nonce: nonce, pin_salt: "AA==", expires_in_secs: 120),
            .init(challenge_id: id, nonce: salt, pin_salt: salt, expires_in_secs: 120),
            .init(challenge_id: id, nonce: nonce + "\n", pin_salt: salt, expires_in_secs: 120),
            .init(challenge_id: "bad", nonce: nonce, pin_salt: salt, expires_in_secs: 120),
        ] {
            XCTAssertThrowsError(try NativePINChallenge(value, started: .now))
        }
    }

    func testCreationPolicyMatchesAndroidAndDoesNotBlockOlderPINs() throws {
        let policy = NativePINPolicy(min_length: 4, max_length: 6, require_numeric: true,
                                     reject_repeated_digits: true, max_consecutive_identical: 2,
                                     reject_sequential_digits: true)
        for value in ["", "12", "1234", "4321", "7771", "4123123", "０１２３", "12a4", "55\n7"] {
            XCTAssertThrowsError(try policy.validateNew(value, confirmation: value))
        }
        XCTAssertThrowsError(try policy.validateNew("2580", confirmation: "2581"))
        XCTAssertNoThrow(try policy.validateNew("2580", confirmation: "2580"))
        XCTAssertNoThrow(try NativePINPolicy.validate("4321"))
        XCTAssertThrowsError(try NativePINPolicy.validate(String(repeating: "1", count: 129)))
    }
}
