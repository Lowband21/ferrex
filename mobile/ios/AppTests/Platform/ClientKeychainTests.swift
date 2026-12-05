import FerrexFoundation
import Foundation
import Security
import XCTest

/// FerrexApp hosts the client tests and its simulator build is signed ad hoc
/// with its own Keychain access group (scripts/project.py), so client code can
/// use the real Keychain here. Each case uses its own service and deletes it;
/// none touches the app's own `app.ferrex.client` items.
final class ClientKeychainTests: XCTestCase {
    func testASessionAndDeviceIdentityInTheAppKeychainSurviveARelaunch() async throws {
        let service = "app.ferrex.client.tests." + UUID().uuidString
        defer {
            SecItemDelete([kSecClass as String: kSecClassGenericPassword,
                           kSecAttrService as String: service] as CFDictionary)
        }
        let scope = SessionVault.Scope(server: "fixture-server", account: "fixture-account")
        let credentials = SessionVault.Credentials(bytes: Data(UUID().uuidString.utf8))
        let vault = SessionVault(store: KeychainSecretStore(service: service))
        let signIn = await vault.begin(scope)
        try await vault.publish(credentials, for: signIn)
        let deviceID = try await DeviceSigningIdentity(store: KeychainSecretStore(service: service),
                                                       serverIdentity: "fixture-server").deviceID()
        // A relaunch: new instances over the same Keychain items.
        let relaunched = SessionVault(store: KeychainSecretStore(service: service))
        let restoring = await relaunched.begin(scope)
        let restored = try await relaunched.restoredCandidate(for: restoring)
        XCTAssertEqual(restored, credentials)
        let restoredID = try await DeviceSigningIdentity(store: KeychainSecretStore(service: service),
                                                         serverIdentity: "fixture-server").deviceID()
        XCTAssertEqual(restoredID, deviceID)
    }
}
