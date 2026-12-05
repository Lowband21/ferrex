import Foundation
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
/// - 2: this JSON record.
/// - 1: the raw FlatBuffer `AuthToken` of the earlier password-only login
///   (`api/v1/auth/login`). It has no device session, and refresh cannot add
///   one, so it is only recognised (`NativeStoredSession.passwordOnly`) and the
///   owner retires it to sign-in.
struct NativeSessionCredential: Equatable, Sendable {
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

    /// Reads a version 2 record. Anything else, including a version 1 record,
    /// is not a usable session and throws.
    init(_ bytes: Data) throws {
        guard case .deviceBound(let value) = try Self.stored(bytes) else { throw NativeSessionWireError.passwordOnly }
        self = value
    }

    /// The answer to a device login: JSON `ApiResponse<DeviceAuthToken>`.
    init(deviceLogin data: Data) throws {
        try self.init(answer: data)
    }

    /// The answer to refreshing `previous`: JSON `ApiResponse<AuthToken>`. A
    /// rotation that changes the account or the device session is refused.
    init(refreshed data: Data, replacing previous: NativeSessionCredential) throws {
        try self.init(answer: data)
        guard account == previous.account, deviceSession == previous.deviceSession else {
            throw NativeSessionWireError.bindingChanged
        }
    }

    private init(access: String, refresh: String, account: String, session: UUID, deviceSession: UUID) {
        self.access = access
        self.refresh = refresh
        self.account = account
        self.session = session
        self.deviceSession = deviceSession
    }

    /// The server's token fields shared by `DeviceAuthToken` and `AuthToken`.
    /// Absent and null mean absence: a usable login has every one of them.
    private struct TokenWire: Decodable {
        let access_token: String?
        let refresh_token: String?
        let expires_in: UInt32?
        let session_id: UUID?
        let device_session_id: UUID?
        let user_id: UUID?
        let scope: String?
    }

    private init(answer data: Data) throws {
        let envelope: NativeEnvelope<TokenWire>
        do { envelope = try JSONDecoder().decode(NativeEnvelope<TokenWire>.self, from: data) }
        catch { throw NativeSessionWireError.undecodable }
        let token = envelope.data
        guard envelope.status == "success", token.scope == "full",
              let access = token.access_token, !access.isEmpty,
              let refresh = token.refresh_token, !refresh.isEmpty,
              let expires = token.expires_in, expires > 0,
              let user = token.user_id, let session = token.session_id,
              let device = token.device_session_id else {
            throw NativeSessionWireError.incomplete
        }
        self.init(access: access, refresh: refresh, account: user.uuidString.lowercased(),
                  session: session, deviceSession: device)
    }

    /// The version 2 vault record.
    private struct Record: Codable {
        static let format = "ferrex.native-session"
        let format: String
        let version: Int
        let access_token: String
        let refresh_token: String
        let account_id: String
        let session_id: String
        let device_session_id: String
    }

    /// The bytes `SessionVault` stores for this login.
    func encoded() throws -> Data {
        try JSONEncoder().encode(Record(
            format: Record.format, version: 2, access_token: access, refresh_token: refresh, account_id: account,
            session_id: session.uuidString.lowercased(), device_session_id: deviceSession.uuidString.lowercased()))
    }

    /// Reads what the vault holds for a login. Bytes that are neither record
    /// version throw `SessionVault.Failure.corrupt`.
    static func stored(_ bytes: Data) throws -> NativeStoredSession {
        if let record = try? JSONDecoder().decode(Record.self, from: bytes) {
            guard record.format == Record.format, record.version == 2,
                  !record.access_token.isEmpty, !record.refresh_token.isEmpty,
                  let account = UUID(uuidString: record.account_id),
                  account.uuidString.lowercased() == record.account_id,
                  let session = UUID(uuidString: record.session_id),
                  let device = UUID(uuidString: record.device_session_id) else {
                throw SessionVault.Failure.corrupt
            }
            return .deviceBound(NativeSessionCredential(access: record.access_token, refresh: record.refresh_token,
                                                        account: record.account_id, session: session, deviceSession: device))
        }
        // A JSON record starts with `{`, which can never be a verifiable
        // FlatBuffer root offset, so the two versions cannot be confused.
        if (try? CheckedFlatBuffers.authToken(bytes)) != nil { return .passwordOnly }
        throw SessionVault.Failure.corrupt
    }
}

/// What a stored login record is.
enum NativeStoredSession: Equatable, Sendable {
    /// A device-bound login (record version 2).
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
    /// Not a successful, full-scope login with tokens, account, session and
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
