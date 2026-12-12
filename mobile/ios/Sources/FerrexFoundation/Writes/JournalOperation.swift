#if os(iOS)
import CryptoKit
import Foundation

/// Content authority that can survive relaunch. The ephemeral operation and
/// epoch still fence every request. A renewed lease or a scan changes neither
/// the user nor the access policy. A new device, policy or library set does.
struct WriteScope: Equatable, Hashable, Sendable {
    let server: UUID
    let account: UUID
    let device: UUID
    let partition: Data

    init(_ identity: NativeSessionIdentity) throws {
        guard let server = UUID(uuidString: identity.access.serverId),
              let account = UUID(uuidString: identity.access.accountId),
              server.isJournalID, account.isJournalID, identity.deviceID.isJournalID,
              identity.deviceSessionID.isJournalID, UUID(uuidString: identity.account) == account,
              !identity.server.isEmpty, identity.access.policyRevision > 0 else {
            throw JournalError.invalidScope
        }
        self.server = server
        self.account = account
        device = identity.deviceID
        // Length-delimited by JSON. Never persist an entered URL, a route
        // capability, a token, the user's name or the list of libraries.
        // NativeSessionCredential accepts only full sessions today. Reserve
        // the login scope in this first format so a later PIN partition
        // cannot inherit full-session work or strand existing full logins.
        let fields = ["full", identity.server, server.uuidString, account.uuidString, device.uuidString,
                      String(identity.access.policyRevision)]
            + identity.access.permittedLibraryIds.map { $0.lowercased() }.sorted()
        partition = Data(SHA256.hash(data: try JournalOperation.encode(fields)))
    }
}

enum JournalError: Error, Equatable {
    case invalidScope
    case invalidOperation
    case reusedID
    case busy
    case unavailable
    case corrupt
    case full
    case superseded
}

/// Immutable local intent. A family owns the versioned codec for its payload
/// and any checkpoint and receipt. A stream orders dependent intents, e.g.
/// all viewing and manual changes to one title. Different streams may recover
/// independently when a head is offline or needs review.
struct JournalOperation: Equatable, Codable, Sendable {
    let id: UUID
    let family: String
    let stream: String
    let previous: UUID?
    let payload: Data

    init(id: UUID, family: String, stream: String, previous: UUID? = nil, payload: Data) {
        self.id = id
        self.family = family
        self.stream = stream
        self.previous = previous
        self.payload = payload
    }

    func validate() throws {
        guard id.isJournalID, previous != id,
              (1...64).contains(family.utf8.count), (1...256).contains(stream.utf8.count),
              !family.utf8.contains(0), !stream.utf8.contains(0),
              !payload.isEmpty, payload.count <= JournalStore.maxPayloadBytes else { throw JournalError.invalidOperation }
    }

    /// Stable encoding also makes repeated producer calls under the same
    /// operation ID distinguishable from a different intent reusing that ID.
    static func encode<T: Encodable>(_ value: T) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(value)
    }
}

enum JournalStatus: Codable, Equatable, Sendable {
    case pending
    /// Only readback or an explicit review can settle this command.
    case unresolved
    case committed(Data)
    case conflict
    case rejected(Int)

    var settled: Bool {
        switch self {
        case .pending, .unresolved: false
        case .committed, .conflict, .rejected: true
        }
    }
}

struct JournalRecord: Codable, Equatable, Sendable {
    let operation: JournalOperation
    var status: JournalStatus = .pending
    /// Durable protocol state *before* dispatch, including the exact bytes
    /// of a request whose revision or binding came from an earlier answer.
    var checkpoint: Data?
    var failures = 0
    var retryAt: Date?
    /// A late response cannot settle a newer attempt, even across owners.
    var version = UUID()
}
#endif
