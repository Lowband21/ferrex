import Foundation

/// Synchronous operations deliberately keep persistence and publication in one
/// actor turn. Implementations must be thread-safe. Only item-not-found is nil.
public protocol SecretStore: Sendable {
    func read(_ key: String) throws -> Data?
    func insert(_ data: Data, for key: String) throws
    func replace(_ data: Data, for key: String) throws
}

public enum SecretStoreError: Error, Equatable {
    case duplicate
    case unavailable(Int32)
    case corrupt
}

