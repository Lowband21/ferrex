#if os(iOS)
import Foundation

extension NativeAuthorityOwner {
    private static let enrollmentPath = "api/v1/auth/device/enrollment"

    /// Check the exact pending operation after interruption. A missing receipt
    /// requires the user's explicit choice to check the current phone instead.
    public func enrollmentStatus(for grant: NativeDeviceGrant, currentPhoneOnly: Bool = false) async throws -> NativeEnrollmentStatus {
        try requireDeviceGrant(grant)
        let saved = enrollmentReceipt
        let receipt = saved.flatMap { $0.matches(grant) && !currentPhoneOnly ? $0 : nil }
        var query = [NativeRequest.QueryItem("device_id", grant.deviceSessionID.deviceWireID)]
        if let receipt { query.append(.init("challenge_id", receipt.challenge.deviceWireID)) }
        let response = try await sendDeviceRequest(NativeRequest(path: Self.enrollmentPath, query: query), for: grant)
        guard saved == enrollmentReceipt else { throw NativePINFailure.stale }
        if receipt != nil, response.status == 404 { throw NativePINFailure.missingReceipt }
        let status = try Self.enrollmentValue(NativeEnrollmentStatus.self, from: response)
        try status.validate(grant, receipt: receipt)
        if saved != nil, status.outcome != .pending { try saveEnrollmentReceipt(nil, grant: grant) }
        return status
    }

    /// A single consuming attempt. An uncertain outcome can only lead to
    /// readback, even after cancellation, suspension or relaunch.
    public func enrollPIN(_ pin: String, confirmation: String, status: NativeEnrollmentStatus,
                          for grant: NativeDeviceGrant) async throws -> NativeEnrollmentStatus {
        try requireDeviceGrant(grant)
        guard enrollmentReceipt == nil, status.outcome != .pending,
              status.session_id == grant.sessionID.deviceWireID, status.user_id == grant.account.deviceWireID,
              status.server_id == grant.serverID.deviceWireID, status.device_id == grant.deviceSessionID.deviceWireID
        else { throw NativePINFailure.stale }
        try status.validateEntry(pin, confirmation: confirmation)
        let request = try NativeRequest.json(.post, path: Self.enrollmentPath + "/challenge",
                                             body: ["device_id": grant.deviceSessionID.deviceWireID, "purpose": status.purpose.rawValue])
        let started = ContinuousClock.now
        let response = try await sendDeviceRequest(request, for: grant)
        let issued = try Self.enrollmentValue(NativeEnrollmentChallenge.self, from: response)
        let (challenge, receipt) = try issued.validate(grant, previous: status, started: started)
        let answer = try await pinAnswer(pin: pin, challenge: challenge, account: grant.account, server: grant.server,
                                         device: grant.deviceID, session: grant.deviceSessionID)
        try requireDeviceGrant(grant)
        guard enrollmentReceipt == nil else { throw NativePINFailure.unconfirmed }
        let submit = try NativeRequest.json(.post, path: Self.enrollmentPath, body: answer)
        try challenge.check()
        try saveEnrollmentReceipt(receipt, grant: grant)
        do {
            try challenge.check()
            let result = try await sendDeviceRequest(submit, for: grant)
            guard receipt == enrollmentReceipt else { throw NativePINFailure.stale }
            let outcome = try Self.enrollmentValue(NativeEnrollmentStatus.self, from: result)
            try outcome.validateSubmission(grant, receipt: receipt, challenge: challenge)
            if outcome.outcome != .pending { try saveEnrollmentReceipt(nil, grant: grant) }
            return outcome
        } catch {
            try requireDeviceGrant(grant)
            throw NativePINFailure.unconfirmed
        }
    }

    /// The local sign-in choice is distinct from server trust. Always verify
    /// the current login, device status and account label before persisting.
    public func enablePINSignIn(for grant: NativeDeviceGrant) async throws {
        let status = try await enrollmentStatus(for: grant)
        guard status.trusted, status.account_has_pin, !status.locked, status.outcome != .pending else {
            throw NativePINFailure.stale
        }
        let username = try await deviceAccountName(for: grant)
        try savePIN(NativePINProfile(grant: grant, username: username), grant: grant)
    }

    private static func enrollmentValue<Value: Decodable>(_ type: Value.Type, from response: NativeResponse) throws -> Value {
        if response.status == 401 || response.status == 403 { throw NativePINFailure.passwordRequired }
        guard response.isSuccess else { throw NativePINFailure.refused(response.status) }
        guard let envelope = try? response.decodeJSON(NativeEnvelope<Value>.self), envelope.status == "success" else {
            throw NativePINFailure.invalidResponse
        }
        return envelope.data
    }
}
#endif
