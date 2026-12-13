import Foundation
import FerrexConnectFfi

/// Safe refusal categories for the two PIN flows. A server message, secret
/// or untrusted response is never displayed.
public enum NativePINFailure: Error, Equatable, Sendable {
    case invalidPIN, confirmation, length(Int, Int), numeric, repeated, sequential
    case expired, locked, passwordRequired, invalidResponse, unavailable, stale
    case refused(Int), unconfirmed, missingReceipt
}

/// The account's creation policy. An existing PIN may predate that policy.
public struct NativePINPolicy: Codable, Equatable, Sendable {
    public let min_length: Int
    public let max_length: Int
    public let require_numeric: Bool
    public let reject_repeated_digits: Bool
    public let max_consecutive_identical: Int
    public let reject_sequential_digits: Bool

    var valid: Bool {
        (1...128).contains(min_length) && (min_length...128).contains(max_length) &&
            (0...255).contains(max_consecutive_identical)
    }

    static func validate(_ pin: String) throws {
        guard (1...128).contains(pin.utf16.count), !pin.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !pin.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else {
            throw NativePINFailure.invalidPIN
        }
    }

    public func validateNew(_ pin: String, confirmation: String) throws {
        guard valid else { throw NativePINFailure.invalidResponse }
        try Self.validate(pin)
        guard pin.utf8.elementsEqual(confirmation.utf8) else { throw NativePINFailure.confirmation }
        guard (min_length...max_length).contains(pin.utf16.count) else {
            throw NativePINFailure.length(min_length, max_length)
        }
        if require_numeric && !pin.utf8.allSatisfy({ (48...57).contains($0) }) {
            throw NativePINFailure.numeric
        }
        var run = 1
        var ascending = pin.utf16.count > 1
        var descending = ascending
        for (a, b) in zip(pin.utf16, pin.utf16.dropFirst()) {
            run = a == b ? run + 1 : 1
            if reject_repeated_digits && max_consecutive_identical > 0 && run > max_consecutive_identical {
                throw NativePINFailure.repeated
            }
            ascending = ascending && Int(b) - Int(a) == 1
            descending = descending && Int(a) - Int(b) == 1
        }
        if reject_sequential_digits && (ascending || descending) { throw NativePINFailure.sequential }
    }
}

struct NativePINChallenge: Sendable {
    let id: UUID
    let nonce: String
    let salt: Data
    let deadline: ContinuousClock.Instant

    struct Login: Decodable {
        let challenge_id: String
        let nonce: String
        let pin_salt: String
        let expires_in_secs: Int
    }

    init(_ login: Login, started: ContinuousClock.Instant) throws {
        guard (1...120).contains(login.expires_in_secs) else { throw NativePINFailure.invalidResponse }
        try self.init(id: login.challenge_id, nonce: login.nonce, salt: login.pin_salt, nonceBytes: 32...32,
                      deadline: started.advanced(by: .seconds(login.expires_in_secs)))
    }

    init(id: String, nonce: String, salt: String, nonceBytes: ClosedRange<Int>,
         deadline: ContinuousClock.Instant) throws {
        guard let challenge = UUID(deviceWire: id),
              let decoded = Data(base64Encoded: nonce), nonceBytes.contains(decoded.count),
              decoded.base64EncodedString() == nonce,
              let bytes = Data(base64Encoded: salt), (8...48).contains(bytes.count),
              bytes.base64EncodedString() == salt else { throw NativePINFailure.invalidResponse }
        self.id = challenge
        self.nonce = nonce
        self.salt = bytes
        self.deadline = deadline
        try check()
    }

    func check(at now: ContinuousClock.Instant = .now) throws {
        try Task.checkCancellation()
        guard now < deadline else { throw NativePINFailure.expired }
    }
}

/// Serialise the 64 MiB Argon2 computations off the main actor. Check both
/// expiry and cancellation again after any non-interruptible derivation.
actor NativePINProof {
    static let shared = NativePINProof()

    func derive(_ pin: String, for challenge: NativePINChallenge) throws -> String {
        try challenge.check()
        try NativePINPolicy.validate(pin)
        var bytes = Data(pin.utf8)
        defer { bytes.resetBytes(in: 0..<bytes.count) }
        guard let proof = deriveDevicePinProof(pin: bytes, salt: challenge.salt) else {
            throw NativePINFailure.invalidPIN
        }
        try challenge.check()
        return proof
    }
}

/// No raw PIN, user name or credential travels with this device proof.
struct NativePINAnswer: Encodable {
    let device_id: String
    let challenge_id: String
    let client_proof: String
    let device_signature: String
}
