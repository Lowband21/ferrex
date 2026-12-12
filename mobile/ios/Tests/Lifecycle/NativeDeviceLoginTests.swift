#if os(iOS)
import AVFoundation
import FlatBuffers
import Foundation
import FerrexPresentationCore
import XCTest
@testable import FerrexFoundation

/// Device-bound sign-in over the production owner and the real Rust
/// lifecycle, with controlled server answers (`SessionAPIFixture`).
@MainActor
final class NativeDeviceLoginTests: XCTestCase {
    private let alice = SessionAPIFixture.account("alice")
    private let devicePath = "api/v1/auth/device/login"
    private let identity = NativeClientIdentity(keychainService: "org.ferrex.tests", selectionKey: "device-login-selection",
                                                deviceName: " Test iPhone ", capabilities: NativeClientIdentity.phoneCapabilities,
                                                appVersion: " 1.2.3 ")

    func testSignInIsADeviceLoginAsThisDeviceAndSurvivesRelaunch() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let owner = try started(fixture, store: store)
        try await signIn(owner, "alice")
        let ready = try XCTUnwrap(owner.session.state.identity)
        let deviceID = try XCTUnwrap(owner.deviceID)
        XCTAssertEqual(ready.deviceID, deviceID)
        XCTAssertEqual(ready.deviceSessionID, UUID(uuidString: SessionAPIFixture.deviceSession("alice")))

        let login = try XCTUnwrap(fixture.logins.last)
        XCTAssertEqual(login.username, "alice")
        XCTAssertEqual(login.device_info, SessionAPIFixture.DeviceLogin.Device(
            device_id: deviceID.uuidString.lowercased(), device_name: "Test iPhone", platform: "ios", app_version: "1.2.3"))
        XCTAssertFalse(login.remember_device)
        let sent = try XCTUnwrap(fixture.lifecycle.last { $0.path == devicePath })
        let raw = try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap(sent.body)) as? [String: Any])
        XCTAssertNotNil(raw["remember_device"], "remember_device is always sent")
        XCTAssertNil(raw["device_public_key"], "a plain sign-in sends no key")
        XCTAssertNil(raw["device_key_alg"])
        XCTAssertEqual(sent.headers["User-Agent"], "FerrexIOS/1", "the server fingerprints this device by it")
        XCTAssertEqual(sent.headers["Accept"], "application/json")
        XCTAssertEqual(fixture.count("api/v1/auth/login"), 0, "password-only login is never used")
        owner.stop()

        // The stored record restores the same device-bound session.
        let relaunched = try started(fixture, store: store)
        defer { relaunched.stop() }
        try await relaunched.connect(input: "https://one.example")
        try await eventually { relaunched.session.state.identity?.account == self.alice }
        XCTAssertEqual(fixture.logins.count, 1, "a relaunch does not sign in again")
        XCTAssertEqual(relaunched.session.state.identity?.deviceSessionID, ready.deviceSessionID)
        XCTAssertEqual(relaunched.session.state.identity?.deviceID, deviceID)
    }

    func testDisplayNameSurvivesRememberAndRelaunchWithoutBecomingIdentity() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let first = try started(fixture, store: store)
        try await first.connect(input: "https://one.example")
        let initial = try XCTUnwrap(first.deviceID)
        try await first.login(username: "alice", password: "fixture", deviceName: "  Desk 📱 ")
        try await eventually { first.session.state.identity != nil }
        try await first.rememberDevice(password: "fixture")
        try await eventually { first.session.state.identity != nil }
        XCTAssertEqual(fixture.deviceNames, ["Desk 📱", "Desk 📱"])
        let key = try XCTUnwrap(fixture.logins.last?.device_public_key)
        first.stop()

        let owner = try started(fixture, store: store)
        defer { owner.stop() }
        XCTAssertEqual(owner.proposedDeviceName, "Desk 📱")
        try await owner.connect(input: "https://one.example")
        try await eventually { owner.session.state.identity != nil }
        do {
            try await owner.login(username: "alice", password: "fixture", deviceName: "Bad\nname")
            XCTFail("invalid name sent")
        } catch { XCTAssertEqual(error as? NativeSignInFailure, .invalidDeviceName) }
        XCTAssertEqual(owner.session.state.identity?.deviceID, initial)
        XCTAssertEqual(fixture.logins.count, 2)
        try await owner.login(username: "alice", password: "fixture", deviceName: "Kitchen")
        try await eventually { owner.session.state.identity != nil }
        try await owner.rememberDevice(password: "fixture")
        try await eventually { owner.session.state.identity != nil }
        XCTAssertEqual(fixture.logins.last?.device_public_key, key)
        XCTAssertEqual(fixture.deviceNames.suffix(2), ["Kitchen", "Kitchen"])
        XCTAssertEqual(Set(fixture.logins.map { $0.device_info.device_id }), [initial.uuidString.lowercased()])
        try await owner.connect(input: "https://two.example")
        XCTAssertEqual(owner.proposedDeviceName, "Test iPhone")
        XCTAssertNotEqual(owner.deviceID, initial)
    }

    func testRefreshKeepsTheDeviceSession() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let device = owner.session.state.identity?.deviceSessionID
        fixture.rejected = ["access-alice-1"]
        let answer = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(answer.status, 200)
        XCTAssertEqual(fixture.product.last?.headers["Authorization"], "Bearer access-alice-2")
        let refresh = try XCTUnwrap(fixture.lifecycle.last { $0.path == "api/v1/auth/refresh" })
        XCTAssertEqual(refresh.headers["User-Agent"], "FerrexIOS/1")
        XCTAssertEqual(refresh.headers["Accept"], "application/json")
        try await eventually { owner.session.state.identity != nil }
        XCTAssertEqual(owner.session.state.identity?.deviceSessionID, device)
    }

    func testRevokedDeviceRefusesRefreshAndExpiresTheSession() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let server = try XCTUnwrap(owner.session.state.server)
        // The server answers refresh for a revoked device session with 403.
        fixture.rejected = ["access-alice-1"]
        fixture.refreshStatus = 403
        do { _ = try await owner.send(NativeRequest(path: "api/v1/probe")); XCTFail("a revoked device answered") }
        catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        try await eventually { owner.session.state == .expired(server: server) }
        XCTAssertEqual(fixture.refreshCount, 1)
    }

    func testRememberDeviceSendsThisDevicesKeyAndReplacesTheSession() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let owner = try started(fixture, store: store)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let before = try XCTUnwrap(owner.session.state.identity)
        let server = before.server

        try await owner.rememberDevice(password: "fixture")
        try await eventually {
            guard let now = owner.session.state.identity else { return false }
            return now.authority.epoch != before.authority.epoch
        }
        let after = try XCTUnwrap(owner.session.state.identity)
        XCTAssertEqual(after.account, alice)
        XCTAssertEqual(after.deviceID, before.deviceID)
        XCTAssertEqual(after.deviceSessionID, before.deviceSessionID)

        let remembered = try XCTUnwrap(fixture.logins.last)
        XCTAssertEqual(fixture.logins.count, 2)
        XCTAssertEqual(remembered.username, "alice", "the username is read as the current account")
        XCTAssertEqual(remembered.device_info, fixture.logins.first?.device_info, "the same device record is kept")
        XCTAssertTrue(remembered.remember_device)
        XCTAssertEqual(remembered.device_key_alg, "ed25519")
        let key = try await DeviceSigningIdentity(store: store, serverIdentity: server).publicKeyBase64()
        XCTAssertEqual(remembered.device_public_key, key)

        let answer = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(answer.status, 200)
        XCTAssertEqual(fixture.product.last?.headers["Authorization"], "Bearer access-alice-2")
    }

    func testRefusedOrMismatchedRememberLeavesTheSessionAsItWas() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        do { try await owner.rememberDevice(password: "fixture"); XCTFail("remembered without a session") }
        catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }
        try await signIn(owner, "alice")
        let before = try XCTUnwrap(owner.session.state.identity)

        fixture.loginStatus = 401
        do { try await owner.rememberDevice(password: "wrong"); XCTFail("a refused password remembered the device") }
        catch { XCTAssertEqual(error as? NativeSignInFailure, .refused(status: 401)) }
        fixture.loginStatus = nil
        fixture.loginAnswersFor = "bob"
        do { try await owner.rememberDevice(password: "fixture"); XCTFail("another account was adopted") }
        catch { XCTAssertEqual(error as? NativeSignInFailure, .accountMismatch) }

        try await settle()
        XCTAssertEqual(owner.session.state.identity?.authority, before.authority)
        let answer = try await owner.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(answer.status, 200)
        XCTAssertEqual(fixture.product.last?.headers["Authorization"], "Bearer access-alice-1")
    }

    func testPasswordOnlySessionFromAnEarlierVersionIsRetiredToSignIn() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let first = try started(fixture, store: store)
        try await signIn(first, "alice")
        let server = try XCTUnwrap(first.session.state.server)
        first.stop()
        // What the earlier password-only login stored: a raw FlatBuffer AuthToken.
        let vault = SessionVault(store: store)
        let scope = SessionVault.Scope(server: server, account: alice)
        let earlier = await vault.begin(scope)
        try await vault.publish(.init(bytes: passwordOnlyRecord()), for: earlier)

        let validations = fixture.count("api/v1/users/me")
        let owner = try started(fixture, store: store)
        defer { owner.stop() }
        try await owner.connect(input: "https://one.example")
        try await eventually {
            if case .signedOut(_, .noSession) = owner.session.state { return true }
            return false
        }
        XCTAssertEqual(fixture.count("api/v1/users/me"), validations, "the retired session is never sent")
        let restored = SessionVault(store: store)
        let readBack = await restored.begin(scope)
        let stored = try await restored.restoredCandidate(for: readBack)
        XCTAssertNil(stored, "the password-only record is cleared")
        let selection = try XCTUnwrap(try store.read(identity.selectionKey))
        let remembered = try XCTUnwrap(JSONSerialization.jsonObject(with: selection) as? [String: Any])
        XCTAssertTrue(remembered["account"] == nil || remembered["account"] is NSNull)

        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity?.account == self.alice }
    }

    // MARK: - Helpers

    private func passwordOnlyRecord() -> Data {
        var builder = FlatBufferBuilder(initialSize: 256)
        let access = builder.create(string: "access-alice-1")
        let refresh = builder.create(string: "refresh-alice")
        let uuid = UUID(uuidString: alice)!.uuid
        let id = ferrex_ids_Uuid(b0: uuid.0, b1: uuid.1, b2: uuid.2, b3: uuid.3, b4: uuid.4, b5: uuid.5, b6: uuid.6, b7: uuid.7,
                                b8: uuid.8, b9: uuid.9, b10: uuid.10, b11: uuid.11, b12: uuid.12, b13: uuid.13, b14: uuid.14, b15: uuid.15)
        let root = ferrex_auth_AuthToken.createAuthToken(&builder, accessTokenOffset: access, refreshTokenOffset: refresh,
                                                       expiresIn: 300, sessionId: id, userId: id, scope: .full)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }
    private func started(_ fixture: SessionAPIFixture, store: MemorySecretStore = MemorySecretStore()) throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, identity: identity)
        try owner.start()
        return owner
    }
    private func signIn(_ owner: NativeAuthorityOwner, _ user: String) async throws {
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: user, password: "fixture")
        let account = SessionAPIFixture.account(user)
        try await eventually { owner.session.state.identity?.account == account }
    }
    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<250 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled sign-in transition did not complete")
        throw NativeRequestError.stale
    }
    private func settle() async throws {
        for _ in 0..<10 { await Task.yield() }
        try await Task.sleep(for: .milliseconds(150))
    }
}
#endif
