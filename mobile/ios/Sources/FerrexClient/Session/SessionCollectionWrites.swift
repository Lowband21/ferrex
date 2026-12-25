import FerrexConnectFfi
import FerrexFoundation

extension SessionModel {
    public func enqueueCollection(_ command: CollectionWrite,
                                  for identity: NativeSessionIdentity) async throws -> NativeCollectionWriteStatus {
        guard let writeOwner else { throw NativeRequestError.notReady }
        return try await writeOwner.enqueueCollection(command, for: identity)
    }

    public func collectionStatus(_ operation: String,
                                 for identity: NativeSessionIdentity) async throws -> NativeCollectionWriteStatus? {
        guard let writeOwner else { throw NativeRequestError.notReady }
        return try await writeOwner.collectionStatus(operation, for: identity)
    }

    public func pendingCollectionWrites(for identity: NativeSessionIdentity) async throws -> [CollectionWrite] {
        guard let writeOwner else { throw NativeRequestError.notReady }
        return try await writeOwner.pendingCollectionWrites(for: identity)
    }

    public func resolveCollection(_ operation: String,
                                  for identity: NativeSessionIdentity) async throws -> NativeCollectionWriteStatus {
        guard let writeOwner else { throw NativeRequestError.notReady }
        return try await writeOwner.resolveCollection(operation, for: identity)
    }
}

extension SessionModel: CollectionWriter {
    func accept(_ command: CollectionWrite, for identity: NativeSessionIdentity) async throws -> CollectionSaveResult {
        try await enqueueCollection(command, for: identity).clientResult
    }

    func outstanding(for identity: NativeSessionIdentity) async throws -> [CollectionWrite] {
        try await pendingCollectionWrites(for: identity)
    }

    func disposition(_ operation: String, resolve: Bool,
                     for identity: NativeSessionIdentity) async throws -> CollectionSaveResult? {
        if resolve { return try await resolveCollection(operation, for: identity).clientResult }
        return try await collectionStatus(operation, for: identity)?.clientResult
    }
}

private extension NativeCollectionWriteStatus {
    var clientResult: CollectionSaveResult {
        switch self {
        case .pending: .pending
        case .unresolved: .unresolved
        case .committed(_, _, let available): .committed(available: available)
        case .conflict: .conflict
        }
    }
}
