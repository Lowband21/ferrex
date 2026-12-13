import Foundation
import FerrexConnectFfi
import FerrexPresentationCore

/// One device-bound login: what the owner keeps in `SessionVault`, which
/// stores `encoded()` as one opaque value and never writes access and refresh
/// credentials separately.
///
/// Sign-in is `POST api/v1/auth/device/login` and rotation is
/// `POST api/v1/auth/refresh`, both JSON, as on Android and desktop. Every
/// login carries the server's device session: that is what the remote channel
/// (`api/v1/remote`) and enrolment require.
///
/// Stored record versions:
/// - 3: a PIN login, explicitly playback-scoped and bound to the server UUID.
/// - 2: a full device password login. Older apps must never open a PIN
///   record as a full login.
/// - 1: the raw FlatBuffer `AuthToken` of the earlier password-only login
///   (`api/v1/auth/login`). It has no device session, and refresh cannot add
///   one, so it is only recognised (`NativeStoredSession.passwordOnly`) and the
///   owner retires it to sign-in.
struct NativeSessionCredential: Equatable, Sendable, CustomStringConvertible {
    var description: String { "NativeSessionCredential(redacted)" }

    private static func validToken(_ token: String) -> Bool {
        !token.isEmpty && token.utf8.allSatisfy { (33...126).contains($0) }
    }

    /// The bearer for requests and sockets.
    let access: String
    /// The rotating refresh credential.
    let refresh: String
    /// Canonical lowercased account UUID (Rust's `AccountKey`).
    let account: String
    /// The server's auth session. Every refresh replaces it.
    let session: UUID
    /// The server's device session this login is bound to. Enrolment and PIN
    /// endpoints call it `device_id`. A refresh keeps it.
    let deviceSession: UUID
    /// Non-secret navigation identity for this sign-in, independent of
    /// token rotation and of the device registration reused across logins.
    let loginGeneration: UUID

    let scope: NativeSessionScope
    /// The verified server at PIN enrolment, checked again on every lease.
    let pinServerID: UUID?

    /// Reads a device-bound record. Anything else, including a version 1 record,
    /// is not a usable session and throws.
    init(_ bytes: Data) throws {
        guard case .deviceBound(let value) = try Self.stored(bytes) else { throw NativeSessionWireError.passwordOnly }
        self = value
    }

    /// The answer to a device login: JSON `ApiResponse<DeviceAuthToken>`.
    init(deviceLogin data: Data) throws {
        try self.init(answer: data, scope: .full, pinServerID: nil)
    }

    /// Only the result of a local PIN challenge may start a playback session.
    init(pinLogin data: Data, account: UUID, deviceSession: UUID, serverID: UUID) throws {
        try self.init(answer: data, scope: .playback, pinServerID: serverID)
        guard serverID.isNonzeroIdentifier, self.account == account.uuidString.lowercased(),
              self.deviceSession == deviceSession else {
            throw NativeSessionWireError.bindingChanged
        }
    }

    /// The answer to refreshing `previous`: JSON `ApiResponse<AuthToken>`. A
    /// rotation that changes the account or the device session is refused.
    init(refreshed data: Data, replacing previous: NativeSessionCredential) throws {
        try self.init(answer: data, scope: previous.scope, pinServerID: previous.pinServerID,
                      generation: previous.loginGeneration)
        guard account == previous.account, deviceSession == previous.deviceSession else {
            throw NativeSessionWireError.bindingChanged
        }
    }

    private init(access: String, refresh: String, account: String, session: UUID, deviceSession: UUID,
                 scope: NativeSessionScope, pinServerID: UUID?, generation: UUID) {
        self.loginGeneration = generation
        self.scope = scope
        self.pinServerID = pinServerID
        self.access = access
        self.refresh = refresh
        self.account = account
        self.session = session
        self.deviceSession = deviceSession
    }

    /// The server's token fields shared by `DeviceAuthToken` and `AuthToken`.
    /// Absent and null mean absence: a usable login has every one of them.
    private struct TokenWire: Decodable, SensitiveSessionValue {
        let access_token: String?
        let refresh_token: String?
        let expires_in: UInt32?
        let session_id: UUID?
        let device_session_id: UUID?
        let user_id: UUID?
        let scope: String?
    }

    private init(answer data: Data, scope: NativeSessionScope, pinServerID: UUID?, generation: UUID = UUID()) throws {
        let envelope: NativeEnvelope<TokenWire>
        do { envelope = try JSONDecoder().decode(NativeEnvelope<TokenWire>.self, from: data) }
        catch { throw NativeSessionWireError.undecodable }
        let token = envelope.data
        guard envelope.status == "success", token.scope == scope.rawValue,
              let access = token.access_token, Self.validToken(access),
              let refresh = token.refresh_token, Self.validToken(refresh),
              let expires = token.expires_in, expires > 0,
              let user = token.user_id, user.isNonzeroIdentifier,
              let session = token.session_id, session.isNonzeroIdentifier,
              let device = token.device_session_id, device.isNonzeroIdentifier else {
            throw NativeSessionWireError.incomplete
        }
        self.init(access: access, refresh: refresh, account: user.uuidString.lowercased(),
                  session: session, deviceSession: device, scope: scope, pinServerID: pinServerID, generation: generation)
    }

    /// The device-bound vault record.
    private struct Record: Codable, SensitiveSessionValue {
        static let format = "ferrex.native-session"
        let format: String
        let version: Int
        let access_token: String
        let refresh_token: String
        let account_id: String
        let session_id: String
        let device_session_id: String
        let scope: NativeSessionScope?
        let pin_server_id: UUID?
        let login_generation: UUID?
    }

    /// The bytes `SessionVault` stores for this login.
    func encoded() throws -> Data {
        try JSONEncoder().encode(Record(
            format: Record.format, version: scope == .full ? 2 : 3, access_token: access, refresh_token: refresh,
            account_id: account, session_id: session.uuidString.lowercased(), device_session_id: deviceSession.uuidString.lowercased(),
            scope: scope == .full ? nil : scope, pin_server_id: pinServerID, login_generation: loginGeneration))
    }

    /// Reads what the vault holds for a login. Bytes that are neither record
    /// version throw `SessionVault.Failure.corrupt`.
    static func stored(_ bytes: Data) throws -> NativeStoredSession {
        if let record = try? JSONDecoder().decode(Record.self, from: bytes) {
            let scope: NativeSessionScope
            switch (record.version, record.scope, record.pin_server_id) {
            case (2, nil, nil): scope = .full
            case (3, .playback?, .some): scope = .playback
            default: throw SessionVault.Failure.corrupt
            }
            guard record.format == Record.format,
                  Self.validToken(record.access_token), Self.validToken(record.refresh_token),
                  record.pin_server_id?.isNonzeroIdentifier != false,
                  UUID(deviceWire: record.account_id) != nil,
                  let session = UUID(deviceWire: record.session_id),
                  let device = UUID(deviceWire: record.device_session_id) else {
                throw SessionVault.Failure.corrupt
            }
            // Before generations were stored, both record versions used
            // the session UUID. Derive a stable identity for that login
            // and persist it with the next rotation.
            guard let generation = record.login_generation
                ?? legacyLoginGeneration(sessionId: session.uuidString.lowercased()).flatMap(UUID.init(uuidString:)),
                generation.isNonzeroIdentifier else { throw SessionVault.Failure.corrupt }
            return .deviceBound(NativeSessionCredential(access: record.access_token, refresh: record.refresh_token,
                                                        account: record.account_id, session: session, deviceSession: device,
                                                        scope: scope, pinServerID: record.pin_server_id,
                                                        generation: generation))
        }
        // A JSON record starts with `{`, which can never be a verifiable
        // FlatBuffer root offset, so the two versions cannot be confused.
        if (try? CheckedFlatBuffers.authToken(bytes)) != nil { return .passwordOnly }
        throw SessionVault.Failure.corrupt
    }
}

/// What a stored login record is.
enum NativeStoredSession: Equatable, Sendable {
    /// A device-bound login (record version 2 or 3).
    case deviceBound(NativeSessionCredential)
    /// A password-only login from before device-bound sign-in (record
    /// version 1). It can never open the remote channel or enrol; the owner
    /// retires it, and the user signs in again once.
    case passwordOnly
}

/// Why a server answer or stored record is not a usable device-bound login.
enum NativeSessionWireError: Error, Equatable {
    /// The answer is not the server's JSON envelope.
    case undecodable
    /// Not a successful login of the expected scope with tokens, account, session and
    /// device session.
    case incomplete
    /// A refresh answered for another account or another device session.
    case bindingChanged
    /// A version 1 (password-only) record where a device-bound one is needed.
    case passwordOnly
}

struct NativeAccessWire: Decodable {
    struct Snapshot: Decodable {
        let account_id: String
        let server_id: String
        let policy_revision: Int64
        let corpus_revision: Int64
        let permitted_library_ids: [String]
        let verified_at: String
        let expires_at: String
        var shared: AccessSnapshot {
            AccessSnapshot(accountId: account_id, serverId: server_id, policyRevision: policy_revision,
                           corpusRevision: corpus_revision, permittedLibraryIds: permitted_library_ids,
                           verifiedAt: verified_at, expiresAt: expires_at)
        }
    }
    struct Lease: Decodable {
        let version: Int64
        let request_nonce: String
        let server_now: String
    }
    let status: String
    let data: Snapshot
    let lease: Lease?
    // This integration requires v2; missing/null never silently grants legacy access.
    var sharedLease: LeaseReply {
        guard let lease else { return .null }
        return .lease(version: lease.version, requestNonce: lease.request_nonce, serverNow: lease.server_now)
    }
}
