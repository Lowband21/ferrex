import Foundation
import FerrexPresentationCore

/// Wire projection only; scope validation precedes any durable publication.
/// The complete original FlatBuffer is the atomic SessionVault record.
struct NativeSessionCredential {
    let access: String
    let refresh: String
    let account: String
    init(_ bytes: Data) throws {
        let token = try CheckedFlatBuffers.authToken(bytes)
        guard token.scope == .full, let user = token.userId,
              let access = token.accessToken, !access.isEmpty,
              let refresh = token.refreshToken, !refresh.isEmpty,
              token.sessionId != nil, token.expiresIn > 0 else {
            throw PlaybackTransportError.staleAuthority
        }
        self.access = access; self.refresh = refresh
        account = UUID(uuid: (user.b0, user.b1, user.b2, user.b3, user.b4, user.b5, user.b6, user.b7,
                              user.b8, user.b9, user.b10, user.b11, user.b12, user.b13, user.b14, user.b15))
            .uuidString.lowercased()
    }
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
