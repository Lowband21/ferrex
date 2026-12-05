#if canImport(Security) && canImport(CryptoKit)
import Foundation
import Security
import XCTest
@testable import FerrexFoundation

/// The real simulator Keychain in the ad-hoc signed engineering test host
/// (simulator-only entitlement, scripts/project.py). Each case uses its own
/// service and deletes it. This is not evidence of device data protection.
final class KeychainSecretStoreTests: XCTestCase {
    private func temporaryService() -> String { "org.ferrex.engineering.tests." + UUID().uuidString }
    private func delete(_ service: String) {
        SecItemDelete([kSecClass as String: kSecClassGenericPassword,
                       kSecAttrService as String: service] as CFDictionary)
    }

    func testInsertRefusesADuplicateAndReplaceUpdatesInPlace() throws {
        let service = temporaryService()
        defer { delete(service) }
        let store = KeychainSecretStore(service: service)
        XCTAssertNil(try store.read("record"))
        try store.insert(Data("first".utf8), for: "record")
        // A concurrent creator's item is never overwritten by insert.
        XCTAssertThrowsError(try store.insert(Data("second".utf8), for: "record")) { error in
            XCTAssertEqual(error as? SecretStoreError, .duplicate)
        }
        try store.replace(Data("third".utf8), for: "record")
        XCTAssertEqual(try KeychainSecretStore(service: service).read("record"), Data("third".utf8))
        XCTAssertNil(try KeychainSecretStore(service: temporaryService()).read("record"))
    }

    func testStoredSessionIsRestoredPerAccountAndRevokedAlone() async throws {
        let service = temporaryService()
        defer { delete(service) }
        let alice = SessionVault.Scope(server: "fixture-server", account: "account-a")
        let bob = SessionVault.Scope(server: "fixture-server", account: "account-b")
        let aliceCredentials = SessionVault.Credentials(bytes: Data(UUID().uuidString.utf8))
        let bobCredentials = SessionVault.Credentials(bytes: Data(UUID().uuidString.utf8))
        let original = SessionVault(store: KeychainSecretStore(service: service))
        let signIn = await original.begin(alice)
        try await original.publish(aliceCredentials, for: signIn)
        // A relaunch: a new vault over the same Keychain items.
        let relaunched = SessionVault(store: KeychainSecretStore(service: service))
        let restoring = await relaunched.begin(alice)
        let candidate = try await relaunched.restoredCandidate(for: restoring)
        XCTAssertEqual(candidate, aliceCredentials)
        do { _ = try await relaunched.credentials(for: restoring); XCTFail("a stored candidate became the session") }
        catch SessionVault.Failure.signedOut {}
        try await relaunched.publish(aliceCredentials, for: restoring)
        let other = SessionVault(store: KeychainSecretStore(service: service))
        let bobSignIn = await other.begin(bob)
        try await other.publish(bobCredentials, for: bobSignIn)
        let stillAlice = try await relaunched.restoredCandidate(for: restoring)
        XCTAssertEqual(stillAlice, aliceCredentials, "another account's session replaced this one")
        try await relaunched.revoke(restoring)
        let next = await relaunched.begin(alice)
        let afterRevoke = try await relaunched.restoredCandidate(for: next)
        XCTAssertNil(afterRevoke)
        let bobTicket = await relaunched.begin(bob)
        let bobCandidate = try await relaunched.restoredCandidate(for: bobTicket)
        XCTAssertEqual(bobCandidate, bobCredentials, "revoking one account removed another's session")
        do { _ = try await relaunched.credentials(for: restoring); XCTFail("a superseded ticket stayed current") }
        catch SessionVault.Failure.stale {}
    }

    func testDeviceIdentitySurvivesRecreationAndDiffersPerServer() async throws {
        let service = temporaryService()
        defer { delete(service) }
        let first = DeviceSigningIdentity(store: KeychainSecretStore(service: service), serverIdentity: "server-a")
        let firstID = try await first.deviceID()
        let firstKey = try await first.publicKeyBase64()
        let recreated = DeviceSigningIdentity(store: KeychainSecretStore(service: service), serverIdentity: "server-a")
        let recreatedID = try await recreated.deviceID()
        let recreatedKey = try await recreated.publicKeyBase64()
        XCTAssertEqual(recreatedID, firstID)
        XCTAssertEqual(recreatedKey, firstKey)
        let other = DeviceSigningIdentity(store: KeychainSecretStore(service: service), serverIdentity: "server-b")
        let otherID = try await other.deviceID()
        let otherKey = try await other.publicKeyBase64()
        XCTAssertNotEqual(otherID, firstID)
        XCTAssertNotEqual(otherKey, firstKey)
    }
}
#endif
