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
