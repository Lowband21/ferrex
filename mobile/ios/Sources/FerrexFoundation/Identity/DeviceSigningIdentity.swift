// Native platform validation is required; Linux host checks do not execute this adapter.
#if canImport(CryptoKit)
import Foundation
import CryptoKit

/// Identity and Ed25519 seed are one Keychain item, so partial creation cannot
/// leave a new ID paired with an old key. The server scope comes from shared
/// connection_profile.identity, never from the bridge's secret loopback URL.
public actor DeviceSigningIdentity {
    private struct Record: Codable, SensitiveSessionValue {
        let version: Int
        let deviceID: UUID
        let seed: Data
    }
    private let store: any SecretStore
    private let key: String

    public init(store: any SecretStore, serverIdentity: String) {
        self.store = store
        self.key = "device-v1-" + SHA256.hash(data: Data(serverIdentity.utf8))
            .map { String(format: "%02x", $0) }.joined()
    }

    private func decode(_ bytes: Data) throws -> Record {
        let value: Record
        do { value = try JSONDecoder().decode(Record.self, from: bytes) }
        catch { throw SecretStoreError.corrupt }
        guard value.version == 1, value.deviceID.isNonzeroIdentifier, value.seed.count == 32 else { throw SecretStoreError.corrupt }
        return value
    }

    private func load(requiring device: UUID? = nil) throws -> Record {
        if let bytes = try store.read(key) {
            let record = try decode(bytes)
            guard device == nil || device == record.deviceID else { throw SecretStoreError.corrupt }
            return record
        }
        // Opening an existing binding may never create a replacement key.
        guard device == nil else { throw SecretStoreError.corrupt }
        let value = Record(version: 1, deviceID: UUID(),
                           seed: Curve25519.Signing.PrivateKey().rawRepresentation)
        do { try store.insert(JSONEncoder().encode(value), for: key) }
        catch SecretStoreError.duplicate {
            guard let winner = try store.read(key) else { throw SecretStoreError.corrupt }
            return try decode(winner)
        }
        return value
    }

    public func deviceID() throws -> UUID { try load().deviceID }
    public func publicKeyBase64() throws -> String {
        try publicKey(load())
    }

    /// Confirm the original record in a single read, including when a plain
    /// password login must omit the key altogether.
    func loginKey(for device: UUID, remember: Bool) throws -> String? {
        let record = try load(requiring: device)
        return remember ? try publicKey(record) : nil
    }

    private func publicKey(_ record: Record) throws -> String {
        try Curve25519.Signing.PrivateKey(rawRepresentation: record.seed)
            .publicKey.rawRepresentation.base64EncodedString()
    }

    /// Ferrex-PIN-v1 || challenge UUID's 16 bytes || decoded nonce || user UUID.
    /// CryptoKit's Curve25519.Signing is Ed25519, not X25519 key agreement.
    public func signPINChallenge(challengeID: UUID, nonceBase64: String, userID: UUID, requiring device: UUID? = nil) throws -> String {
        let record = try load(requiring: device)
        guard let nonce = Data(base64Encoded: nonceBase64), !nonce.isEmpty else {
            throw SecretStoreError.corrupt
        }
        var message = Data("Ferrex-PIN-v1".utf8)
        var challenge = challengeID.uuid
        var user = userID.uuid
        withUnsafeBytes(of: &challenge) { message.append(contentsOf: $0) }
        message.append(nonce)
        withUnsafeBytes(of: &user) { message.append(contentsOf: $0) }
        return try Curve25519.Signing.PrivateKey(rawRepresentation: record.seed)
            .signature(for: message).base64EncodedString()
    }
}
#endif
