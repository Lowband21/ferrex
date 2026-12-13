import Foundation
import FerrexPresentationCore

/// The particular full login that may enrol the phone or review a TV request.
/// An access renewal leaves it intact. A login, token rotation, server change
/// or permission change invalidates it. No bearer leaves the owner.
public struct NativeDeviceGrant: Equatable, Sendable, CustomStringConvertible {
    public let server: String
    public let serverID: UUID
    public let account: UUID
    public let deviceSessionID: UUID
    public let deviceID: UUID
    let sessionID: UUID
    let operation: UUID
    let epoch: UInt64
    let policyRevision: Int64

    public var description: String { "NativeDeviceGrant(redacted)" }
}

extension UUID {
    var deviceWireID: String { uuidString.lowercased() }

    var isNonzeroIdentifier: Bool { deviceWireID != "00000000-0000-0000-0000-000000000000" }

    init?(deviceWire value: String) {
        guard let uuid = UUID(uuidString: value), uuid.deviceWireID == value, uuid.isNonzeroIdentifier else { return nil }
        self = uuid
    }
}

/// An explicit, local quick sign-in choice for the last enrolled phone. Stored
/// in the Keychain with the selection. No PIN, salt, proof or token is kept.
public struct NativePINProfile: Equatable, Codable, Sendable, CustomStringConvertible {
    let serverID: UUID
    let account: UUID
    let deviceSessionID: UUID
    let deviceID: UUID
    public let username: String
    public var description: String { "NativePINProfile(redacted)" }

    init(grant: NativeDeviceGrant, username: String) {
        serverID = grant.serverID
        account = grant.account
        deviceSessionID = grant.deviceSessionID
        deviceID = grant.deviceID
        self.username = username
    }
}

#if os(iOS)
extension NativeAuthorityOwner {
    public var deviceGrant: NativeDeviceGrant? {
        guard nativelyVerified, let ready = session.state.identity, ready.scope == .full,
              let candidate, let login = try? NativeSessionCredential(candidate.bytes), login.scope == .full,
              login.loginGeneration == ready.loginGeneration,
              let account = UUID(deviceWire: ready.account), login.account == ready.account,
              login.deviceSession == ready.deviceSessionID, let server = UUID(deviceWire: ready.access.serverId) else {
            return nil
        }
        return NativeDeviceGrant(server: ready.server, serverID: server, account: account, deviceSessionID: login.deviceSession,
                                 deviceID: ready.deviceID, sessionID: login.session, operation: operation,
                                 epoch: ready.authority.epoch, policyRevision: ready.access.policyRevision)
    }

    func requireDeviceGrant(_ grant: NativeDeviceGrant) throws {
        try Task.checkCancellation()
        guard grant == deviceGrant else { throw NativeRequestError.stale }
    }

    /// Read the account label from this very login. Never accept one from a link.
    public func deviceAccountName(for grant: NativeDeviceGrant) async throws -> String {
        let response = try await sendDeviceRequest(NativeRequest(path: "api/v1/users/me"), for: grant)
        let envelope = try response.requireSuccess().decodeJSON(NativeEnvelope<CurrentUserWire>.self)
        guard envelope.status == "success", envelope.data.id == grant.account.deviceWireID,
              let username = envelope.data.username, username.utf8.count <= 512,
              username.unicodeScalars.contains(where: {
                  !$0.properties.isWhitespace && !$0.properties.isDefaultIgnorableCodePoint
              }),
              !username.unicodeScalars.contains(where: {
                  $0.properties.isBidiControl || $0.properties.generalCategory == .control ||
                      $0.properties.generalCategory == .lineSeparator || $0.properties.generalCategory == .paragraphSeparator
              })
        else { throw NativeRequestError.undecodable }
        return username
    }
}
#endif
