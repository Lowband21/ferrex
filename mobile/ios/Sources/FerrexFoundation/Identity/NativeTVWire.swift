import Foundation

struct TVCapabilitiesWire: Decodable {
    let protocol_version: Int
    let enabled: Bool
    let server_id: String
    let proof_format: String
    let key_algorithm: String
    let challenge_ttl_seconds: Int
    let poll_interval_seconds: Int
    let native_client_verified: Bool

    func validate(_ grant: NativeDeviceGrant) throws {
        guard server_id == grant.serverID.deviceWireID else { throw NativeTVFailure.wrongServer }
        guard protocol_version == 1, enabled, proof_format == "ferrex-tv-proof-v1", key_algorithm == "ed25519",
              (1...300).contains(challenge_ttl_seconds), (1...300).contains(poll_interval_seconds) else {
            throw NativeTVFailure.unsupported
        }
    }
}

struct TVStatusWire: Decodable {
    enum State: String, Decodable {
        case pending, approved, issued, denied, cancelled, expired, abandoned
        case unavailable = "authority_unavailable"
    }

    let challenge_id: String
    let revision: String
    let state: State
    let expires_at: String
    let recovery_until: String?
    let poll_interval_seconds: Int

    func validate(after previous: TVStatusWire? = nil) throws -> Date {
        guard UUID(deviceWire: challenge_id) != nil, let number = Int64(revision), number >= 0,
              String(number) == revision, let expires = nativeServerDate(expires_at),
              recovery_until == nil || recovery_until.flatMap(nativeServerDate) != nil,
              (1...300).contains(poll_interval_seconds) else { throw NativeTVFailure.invalidResponse }
        if let previous {
            guard previous.challenge_id == challenge_id, let old = Int64(previous.revision),
                  number > old || (number == old && previous.state == state) else {
                throw NativeTVFailure.invalidResponse
            }
        }
        return expires
    }
}

struct TVReviewWire: Decodable, CustomStringConvertible {
    var description: String { "TVReviewWire(redacted)" }
    let status: TVStatusWire
    let account_id: String
    let device: Device
    let request_digest: String
    let review_handle: String

    struct Device: Decodable {
        let device_id: String
        let key_algorithm: String
        let public_key: String
        let platform: String
        let app_version: String
        let device_name: String
        let hardware_id: String?
        let user_agent: String
        let remember_device: Bool
    }

    func validate(_ grant: NativeDeviceGrant) throws -> Date {
        let expiry = try status.validate()
        guard status.state == .pending, account_id == grant.account.deviceWireID,
              request_digest.utf8.count == 64,
              request_digest.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
              canonicalBase64(review_handle), canonicalBase64(device.public_key),
              UUID(deviceWire: device.device_id) != nil, device.key_algorithm == "ed25519",
              (1...64).contains(device.platform.utf8.count),
              device.platform.utf8.allSatisfy({ byte in
                  (48...57).contains(byte) || (65...90).contains(byte) || (97...122).contains(byte) ||
                      byte == 45 || byte == 46 || byte == 95
              }),
              NativeClientIdentity.displayName(device.device_name) != nil, validText(device.device_name, limit: 512),
              validText(device.app_version, limit: 64), validText(device.user_agent, limit: 256),
              device.hardware_id.map({ !$0.isEmpty && validText($0, limit: 256) }) ?? true else {
            throw NativeTVFailure.invalidResponse
        }
        return expiry
    }

    private func canonicalBase64(_ value: String) -> Bool {
        guard value.utf8.count == 44, let decoded = Data(base64Encoded: value), decoded.count == 32 else { return false }
        return decoded.base64EncodedString() == value
    }

    private func validText(_ value: String, limit: Int) -> Bool {
        value.utf8.count <= limit && !value.unicodeScalars.contains {
            $0.properties.isBidiControl || $0.properties.generalCategory == .control ||
                $0.properties.generalCategory == .lineSeparator || $0.properties.generalCategory == .paragraphSeparator
        }
    }
}

struct TVDecisionWire: Encodable, CustomStringConvertible {
    var description: String { "TVDecisionWire(redacted)" }
    let decision_id: String
    let expected_revision: String
    let request_digest: String
    let review_handle: String
    let approve: Bool

    init(review: TVReviewWire, approve: Bool, date: Date) throws {
        let millis = date.timeIntervalSince1970 * 1000
        guard millis.isFinite, millis >= 0, millis < 281_474_976_710_656 else { throw NativeTVFailure.invalidClock }
        // UUIDv7. Keep the random suffix and RFC variant, replace the high
        // 48 bits with the big-endian millisecond timestamp and set version 7.
        var bytes = UUID().uuid
        var timestamp = UInt64(millis).bigEndian
        withUnsafeMutableBytes(of: &bytes) { buffer in
            withUnsafeBytes(of: &timestamp) { buffer[0..<6].copyBytes(from: $0.suffix(6)) }
            buffer[6] = (buffer[6] & 0x0f) | 0x70
            buffer[8] = (buffer[8] & 0x3f) | 0x80
        }
        self.decision_id = UUID(uuid: bytes).deviceWireID
        self.expected_revision = review.status.revision
        self.request_digest = review.request_digest
        self.review_handle = review.review_handle
        self.approve = approve
    }
}
