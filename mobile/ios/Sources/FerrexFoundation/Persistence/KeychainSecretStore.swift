// Native platform validation is required; Linux host checks do not execute this adapter.
#if canImport(Security)
import Foundation
import Security

/// No iCloud migration or access-group sharing. Reads while locked before first
/// unlock fail without replacing identity; callers retry after protected-data
/// availability. A whole session is stored as one atomic Keychain item.
public struct KeychainSecretStore: SecretStore {
    private let service: String
    public init(service: String) { self.service = service }

    private func query(_ key: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service,
         kSecAttrAccount as String: key,
         kSecAttrSynchronizable as String: false]
    }

    public func read(_ key: String) throws -> Data? {
        var request = query(key)
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw SecretStoreError.unavailable(status) }
        guard let data = result as? Data else { throw SecretStoreError.corrupt }
        return data
    }

    public func insert(_ data: Data, for key: String) throws {
        var request = query(key)
        request[kSecValueData as String] = data
        request[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(request as CFDictionary, nil)
        if status == errSecDuplicateItem { throw SecretStoreError.duplicate }
        guard status == errSecSuccess else { throw SecretStoreError.unavailable(status) }
    }

    public func replace(_ data: Data, for key: String) throws {
        let status = SecItemUpdate(query(key) as CFDictionary,
                                  [kSecValueData as String: data] as CFDictionary)
        if status == errSecItemNotFound {
            // Do not overwrite a concurrent creator. The caller must reload.
            try insert(data, for: key)
        } else if status != errSecSuccess {
            throw SecretStoreError.unavailable(status)
        }
    }
}
#endif
