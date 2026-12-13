#if os(iOS)
import Foundation

extension NativeAuthorityOwner {
    /// A PIN login starts from a deliberate local choice. No caller or link
    /// supplies an account UUID, server address or device session for signing.
    public func login(pin: String, profile: NativePINProfile) async throws {
        try NativePINPolicy.validate(pin)
        guard session.state.needsSignIn, pinProfile == profile, let origin = session.state.server else {
            throw NativePINFailure.stale
        }
        try await signIn { server, expected in
            guard self.pinProfile == profile, self.deviceID == profile.deviceID, server == origin else { throw NativePINFailure.stale }
            let started = ContinuousClock.now
            let data = try await self.pinRequest("api/v1/auth/device/pin/challenge",
                                                 body: ["device_id": profile.deviceSessionID.deviceWireID], expected: expected)
            guard self.pinProfile == profile else { throw NativePINFailure.stale }
            guard let reply = try? JSONDecoder().decode(NativeEnvelope<NativePINChallenge.Login>.self, from: data),
                  reply.status == "success" else { throw NativePINFailure.invalidResponse }
            let challenge = try NativePINChallenge(reply.data, started: started)
            let response = try await self.pinAnswer(pin: pin, challenge: challenge, account: profile.account,
                                                    server: server, device: profile.deviceID, session: profile.deviceSessionID)
            try self.require(expected)
            guard self.pinProfile == profile else { throw NativePINFailure.stale }
            try challenge.check()
            let bytes = try await self.pinRequest("api/v1/auth/device/pin", body: response, expected: expected)
            guard self.pinProfile == profile else { throw NativePINFailure.stale }
            try challenge.check()
            do {
                return try NativeSessionCredential(pinLogin: bytes, account: profile.account,
                                                   deviceSession: profile.deviceSessionID, serverID: profile.serverID)
            } catch { throw NativePINFailure.invalidResponse }
        }
    }

    private func pinRequest(_ path: String, body: any Encodable, expected: UUID) async throws -> Data {
        try require(expected)
        let reply: NativeExchange
        do {
            reply = try await connection.exchange(path: path, query: [], method: "POST",
                headers: ["User-Agent": NativeDeviceLogin.userAgent, "Accept": "application/json", "Content-Type": "application/json"],
                body: try JSONEncoder().encode(body), limit: 65_536)
        } catch {
            try require(expected)
            throw NativePINFailure.unavailable
        }
        try require(expected)
        guard (200..<300).contains(reply.status) else { throw NativePINFailure.refused(reply.status) }
        guard reply.body.count <= 65_536 else { throw NativePINFailure.invalidResponse }
        return reply.body
    }

    func pinAnswer(pin: String, challenge: NativePINChallenge, account: UUID, server: String,
                   device: UUID, session: UUID) async throws -> NativePINAnswer {
        let proof = try await NativePINProof.shared.derive(pin, for: challenge)
        try challenge.check()
        let signer = deviceSigner(server: server)
        let signature = try await signer.signPINChallenge(challengeID: challenge.id, nonceBase64: challenge.nonce,
                                                          userID: account, requiring: device)
        try challenge.check()
        return NativePINAnswer(device_id: session.deviceWireID, challenge_id: challenge.id.deviceWireID,
                               client_proof: proof, device_signature: signature)
    }
}
#endif
