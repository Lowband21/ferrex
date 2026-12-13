// Native platform validation is required; Linux host checks do not execute this adapter.
#if canImport(CryptoKit)
import Foundation
import CryptoKit
import XCTest
@testable import FerrexFoundation

final class DeviceSigningIdentityTests: XCTestCase {
    func testLockedAndCorruptStorageNeverRotatesIdentity() async throws {
        let store = MemorySecretStore()
        let original = DeviceSigningIdentity(store: store, serverIdentity: "stable-server")
        let id = try await original.deviceID()
        let key = try await original.publicKeyBase64()
        store.fail(.unavailable(-25308))
        let relaunched = DeviceSigningIdentity(store: store, serverIdentity: "stable-server")
        do { _ = try await relaunched.deviceID(); XCTFail("locked store created identity") } catch {}
        store.fail(nil)
        let restoredID = try await relaunched.deviceID()
        let restoredKey = try await relaunched.publicKeyBase64()
        XCTAssertEqual(restoredID, id)
        XCTAssertEqual(restoredKey, key)
        store.corruptAll()
        do { _ = try await relaunched.deviceID(); XCTFail("corrupt store rotated identity") } catch {}
    }
    func testLoginAndProofCannotCreateOrSubstituteAnExistingDevice() async throws {
        let store = MemorySecretStore()
        let signer = DeviceSigningIdentity(store: store, serverIdentity: "fixture")
        let unrelated = UUID()
        for remember in [false, true] {
            do {
                _ = try await signer.loginKey(for: unrelated, remember: remember)
                XCTFail("accepted a missing device")
            } catch SecretStoreError.corrupt {}
        }
        let id = try await signer.deviceID()
        let key = try await signer.publicKeyBase64()
        let plain = try await signer.loginKey(for: id, remember: false)
        let remembered = try await signer.loginKey(for: id, remember: true)
        XCTAssertNil(plain)
        XCTAssertEqual(remembered, key)
        do {
            _ = try await signer.loginKey(for: unrelated, remember: true)
            XCTFail("accepted another binding")
        } catch SecretStoreError.corrupt {}
        do {
            _ = try await signer.signPINChallenge(challengeID: UUID(), nonceBase64: "AQIDBA==",
                                                  userID: UUID(), requiring: unrelated)
            XCTFail("signed for another binding")
        } catch SecretStoreError.corrupt {}
        let actual = try await signer.deviceID()
        XCTAssertEqual(actual, id)
    }

    func testSignatureUsesBinaryUUIDsAndDecodedNonce() async throws {
        let identity = DeviceSigningIdentity(store: MemorySecretStore(), serverIdentity: "stable-server")
        let challenge = UUID(uuidString: "00112233-4455-6677-8899-aabbccddeeff")!
        let user = UUID(uuidString: "ffeeddcc-bbaa-9988-7766-554433221100")!
        let signature = try await identity.signPINChallenge(challengeID: challenge, nonceBase64: "AQIDBA==", userID: user)
        let publicKey = try await identity.publicKeyBase64()
        let key = try Curve25519.Signing.PublicKey(rawRepresentation: Data(base64Encoded: publicKey)!)
        var message = Data("Ferrex-PIN-v1".utf8)
        message.append(contentsOf: [0x00,0x11,0x22,0x33,0x44,0x55,0x66,0x77,0x88,0x99,0xaa,0xbb,0xcc,0xdd,0xee,0xff])
        message.append(contentsOf: [1,2,3,4])
        message.append(contentsOf: [0xff,0xee,0xdd,0xcc,0xbb,0xaa,0x99,0x88,0x77,0x66,0x55,0x44,0x33,0x22,0x11,0x00])
        XCTAssertTrue(key.isValidSignature(Data(base64Encoded: signature)!, for: message))
        message.append(0)
        XCTAssertFalse(key.isValidSignature(Data(base64Encoded: signature)!, for: message))
    }
}
#endif
