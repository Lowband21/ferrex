import Foundation

/// Persists the shared controllers' opaque slots without decoding/redefining
/// their wire schema. An empty payload is an explicit persisted tombstone.
public struct ControllerStateStore: Sendable {
    private let store: any SecretStore
    private let namespace: String
    public init(store: any SecretStore, namespace: String) {
        self.store = store; self.namespace = namespace
    }
    private func key(_ slot: String) throws -> String {
        let bytes = try JSONEncoder().encode([namespace, slot])
        return "controller-v1-" + bytes.base64EncodedString()
    }
    public func read(slot: String) throws -> Data {
        try store.read(key(slot)) ?? Data()
    }
    public func write(slot: String, bytes: Data) throws {
        try store.replace(bytes, for: key(slot))
    }
}
