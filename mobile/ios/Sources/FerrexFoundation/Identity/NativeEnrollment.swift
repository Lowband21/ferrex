import Foundation

/// Stored before the one consuming POST. Recovery only reads its outcome,
/// never resubmits a proof. Credentials, challenge material and TV codes are
/// excluded even though the selection is in the Keychain.
struct NativeEnrollmentReceipt: Codable, Equatable, Sendable {
    let session: UUID
    let server: UUID
    let account: UUID
    let device: UUID
    let localDevice: UUID
    let challenge: UUID
    let purpose: NativeEnrollmentPurpose

    init(grant: NativeDeviceGrant, challenge: UUID, purpose: NativeEnrollmentPurpose) {
        session = grant.sessionID
        server = grant.serverID
        account = grant.account
        device = grant.deviceSessionID
        localDevice = grant.deviceID
        self.challenge = challenge
        self.purpose = purpose
    }

    func matches(_ grant: NativeDeviceGrant) -> Bool {
        self == NativeEnrollmentReceipt(grant: grant, challenge: challenge, purpose: purpose)
    }
}

enum NativeEnrollmentPurpose: String, Codable, Sendable {
    case create = "create_if_absent"
    case verify = "verify_existing"
}

public enum NativeEnrollmentOutcome: String, Codable, Sendable {
    case pending, succeeded, locked, expired
    case invalidPIN = "pin_invalid"
    case changed = "pin_state_changed"
    case invalidProof = "proof_invalid"
}

public struct NativeEnrollmentStatus: Decodable, Equatable, Sendable {
    struct Operation: Decodable, Equatable, Sendable {
        let challenge_id: String
        let purpose: NativeEnrollmentPurpose
        let state: NativeEnrollmentOutcome
        let expires_at: String
    }
    let server_id: String
    let user_id: String
    let session_id: String
    let device_id: String
    public let account_has_pin: Bool
    public let trusted: Bool
    public let remaining_attempts: UInt8
    private let locked_until: String?
    public let pin_policy: NativePINPolicy
    let operation: Operation?

    public var outcome: NativeEnrollmentOutcome? { operation?.state }
    public var lockedUntil: Date? { locked_until.flatMap(nativeServerDate) }
    public var locked: Bool { remaining_attempts == 0 || (lockedUntil ?? .distantPast) > Date() }
    var purpose: NativeEnrollmentPurpose { account_has_pin ? .verify : .create }

    func validate(_ grant: NativeDeviceGrant, receipt: NativeEnrollmentReceipt?) throws {
        guard server_id == grant.serverID.deviceWireID, user_id == grant.account.deviceWireID,
              session_id == grant.sessionID.deviceWireID, device_id == grant.deviceSessionID.deviceWireID,
              pin_policy.valid, locked_until == nil || lockedUntil != nil else { throw NativePINFailure.invalidResponse }
        if let receipt {
            guard receipt.matches(grant), let operation, operation.challenge_id == receipt.challenge.deviceWireID,
                  operation.purpose == receipt.purpose, nativeServerDate(operation.expires_at) != nil else {
                throw NativePINFailure.invalidResponse
            }
        } else if operation != nil { throw NativePINFailure.invalidResponse }
    }

    /// A consuming reply must arrive while this proof is live. A fresh status
    /// read may confirm the saved receipt even after its challenge expired.
    func validateSubmission(_ grant: NativeDeviceGrant, receipt: NativeEnrollmentReceipt,
                            challenge: NativePINChallenge, receivedAt: ContinuousClock.Instant = .now) throws {
        try challenge.check(at: receivedAt)
        guard receipt.challenge == challenge.id else { throw NativePINFailure.invalidResponse }
        try validate(grant, receipt: receipt)
    }

    public func validateEntry(_ pin: String, confirmation: String) throws {
        if locked { throw NativePINFailure.locked }
        if account_has_pin { try NativePINPolicy.validate(pin) }
        else { try pin_policy.validateNew(pin, confirmation: confirmation) }
    }
}

struct NativeEnrollmentChallenge: Decodable, Sendable {
    let challenge_id: String
    let nonce: String
    let pin_salt: String
    let expires_at: String
    let status: NativeEnrollmentStatus

    func validate(_ grant: NativeDeviceGrant, previous: NativeEnrollmentStatus,
                  started: ContinuousClock.Instant, now: Date = Date()) throws -> (NativePINChallenge, NativeEnrollmentReceipt) {
        guard let id = UUID(deviceWire: challenge_id), let expires = nativeServerDate(expires_at),
              status.operation?.expires_at == expires_at, status.operation?.state == .pending,
              previous.purpose == status.purpose, previous.pin_policy == status.pin_policy else {
            throw NativePINFailure.invalidResponse
        }
        let receipt = NativeEnrollmentReceipt(grant: grant, challenge: id, purpose: previous.purpose)
        try status.validate(grant, receipt: receipt)
        guard !status.locked else { throw NativePINFailure.locked }
        let remaining = expires.timeIntervalSince(now)
        guard remaining > 0 else { throw NativePINFailure.expired }
        let deadline = min(started.advanced(by: .seconds(120)), .now.advanced(by: .seconds(min(remaining, 120))))
        return (try NativePINChallenge(id: challenge_id, nonce: nonce, salt: pin_salt,
                                       nonceBytes: 32...1024, deadline: deadline), receipt)
    }
}

func nativeServerDate(_ value: String) -> Date? {
    // Foundation may accept a timestamp prefix and normalise invalid days.
    // The server emits a complete RFC 3339 instant with an explicit zone.
    guard value.utf8.count <= 35,
          let match = value.wholeMatch(of: /([0-9]{4})-([0-9]{2})-([0-9]{2})T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]{1,9})?(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])/),
          let year = Int(match.1), let month = Int(match.2), let day = Int(match.3),
          DateComponents(calendar: Calendar(identifier: .gregorian), timeZone: TimeZone(secondsFromGMT: 0),
                         year: year, month: month, day: day).isValidDate else { return nil }
    let style = Date.ISO8601FormatStyle(includingFractionalSeconds: value.contains("."))
    return try? Date(value, strategy: style)
}
