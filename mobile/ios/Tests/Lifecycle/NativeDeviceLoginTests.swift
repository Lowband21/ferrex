#if os(iOS)
import AVFoundation
import CryptoKit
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

    func testAdditionalProofsAreSeparateAndRememberingBindsTheSelectedAccount() async throws {
        let fixture = SessionAPIFixture()
        let address = "https://one.example/api/v1/auth/oidc/player"
        fixture.playerURL = address
        let owner = try started(fixture, store: MemorySecretStore())
        defer { owner.stop() }
        try await owner.connect(input: "https://one.example")
        try await eventually { owner.playerSignInURL?.absoluteString == address }
        fixture.loginStatus = 428
        do {
            try await owner.login(username: "alice", password: "fixture")
            XCTFail("password alone opened a session")
        } catch { XCTAssertEqual(error as? NativeSignInFailure, .refused(status: 428)) }
        XCTAssertNil(owner.session.state.identity)
        fixture.loginStatus = nil
        try await owner.login(username: "alice", password: "fixture", code: .authenticator("012345"))
        try await eventually { owner.session.state.identity != nil }
        let password = try XCTUnwrap(fixture.logins.last)
        XCTAssertEqual(password.two_factor_code, "012345")
        XCTAssertNil(password.oidc_code)
        fixture.loginAnswersFor = "alice"
        try await owner.rememberDevice(password: "", code: .provider("player-code"))
        try await eventually { owner.session.state.identity != nil }
        let federated = try XCTUnwrap(fixture.logins.last)
        XCTAssertNil(federated.username)
        XCTAssertNil(federated.password)
        XCTAssertNil(federated.two_factor_code)
        XCTAssertEqual(federated.oidc_code, "player-code")
        XCTAssertEqual(federated.expected_user_id, alice)
        XCTAssertNotNil(federated.device_public_key)
        XCTAssertFalse(String(reflecting: NativeSignInCode.provider("private-code")).contains("private-code"))
        for bad in ["file:///api/v1/auth/oidc/player", "https://one.example/elsewhere", address + "#fragment"] {
            XCTAssertNil(NativeSignInMethods(oidc_player_url: bad).playerURL)
        }
    }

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

    private let enrollment = "api/v1/auth/device/enrollment"
    private let pinLogin = "api/v1/auth/device/pin"

    private func answer(_ data: [String: Any]) throws -> NativeExchange {
        try NativeExchange(body: JSONSerialization.data(withJSONObject: ["status": "success", "data": data]),
                           status: 200, headers: ["content-type": "application/json"])
    }

    private func proof(_ sent: SessionAPIFixture.Sent, grant: NativeDeviceGrant, challenge: UUID,
                       nonce: Data, publicKey: String) throws {
        let answer = try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap(sent.body)) as? [String: String])
        XCTAssertEqual(Set(answer.keys), ["client_proof", "device_signature", "challenge_id", "device_id"])
        XCTAssertEqual(answer["device_id"], grant.deviceSessionID.deviceWireID)
        XCTAssertEqual(answer["challenge_id"], challenge.deviceWireID)
        XCTAssertEqual(answer["client_proof"], "$argon2id$v=19$m=65536,t=3,p=1$AAECAwQFBgcICQoLDA0ODw$8YYMWPSVmHpyJ5RaMSrYPXIgwcO4NdiXmZYwkNdjjys")
        let key = try Curve25519.Signing.PublicKey(rawRepresentation: XCTUnwrap(Data(base64Encoded: publicKey)))
        var bytes = Data("Ferrex-PIN-v1".utf8)
        withUnsafeBytes(of: challenge.uuid) { bytes.append(contentsOf: $0) }
        bytes.append(nonce)
        withUnsafeBytes(of: grant.account.uuid) { bytes.append(contentsOf: $0) }
        let signature = try XCTUnwrap(Data(base64Encoded: XCTUnwrap(answer["device_signature"])))
        XCTAssertTrue(key.isValidSignature(signature, for: bytes))
    }

    func testInterruptedEnrollmentRestoresOnlyReceiptThenSignsInForViewing() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let first = try started(fixture, store: store)
        try await signIn(first, "alice")
        try await first.rememberDevice(password: "fixture")
        try await eventually { first.deviceGrant != nil }
        let grant = try XCTUnwrap(first.deviceGrant)
        let key = try XCTUnwrap(fixture.logins.last?.device_public_key)
        let pin = EnrollmentFixture(grant: grant)
        var posts = 0
        var reads = 0
        fixture.deviceExchange = { [self] request in
            guard request.path.hasPrefix(enrollment) else { return nil }
            XCTAssertEqual(request.headers["User-Agent"], "FerrexIOS/1")
            XCTAssertEqual(request.headers["Authorization"], "Bearer access-alice-2")
            if request.path == enrollment + "/challenge" {
                let challenge = try JSONDecoder().decode([String: String].self, from: XCTUnwrap(request.body))
                XCTAssertEqual(challenge, ["device_id": grant.deviceSessionID.deviceWireID, "purpose": "create_if_absent"])
                return try answer(pin.issue(pin.status("pending")))
            }
            if request.method == "POST" {
                posts += 1
                try proof(request, grant: grant, challenge: pin.challenge, nonce: XCTUnwrap(Data(base64Encoded: pin.nonce)), publicKey: key)
                throw DirectConnectionHost.Failure.unavailable
            }
            XCTAssertEqual(request.query.first, URLQueryItem(name: "device_id", value: grant.deviceSessionID.deviceWireID))
            if request.query.count == 2 {
                reads += 1
                XCTAssertEqual(request.query.last, URLQueryItem(name: "challenge_id", value: pin.challenge.deviceWireID))
                return try answer(pin.status("succeeded", trusted: true))
            }
            return try answer(pin.status(trusted: posts > 0))
        }
        let before = try await first.enrollmentStatus(for: grant)
        XCTAssertFalse(before.account_has_pin)
        for expected in [NativePINFailure.unconfirmed, .stale] {
            do {
                _ = try await first.enrollPIN("2580", confirmation: "2580", status: before, for: grant)
                XCTFail("interrupted request succeeded")
            } catch { XCTAssertEqual(error as? NativePINFailure, expected) }
        }
        XCTAssertNil(first.pinProfile)
        XCTAssertEqual(first.enrollmentReceipt?.challenge, pin.challenge)
        let persisted = String(decoding: try XCTUnwrap(store.read(identity.selectionKey)), as: UTF8.self)
        for value in [pin.nonce, pin.salt, "client_proof", "device_signature", "$argon2", "access-alice-2"] {
            XCTAssertFalse(persisted.contains(value))
        }
        first.stop()

        let owner = try started(fixture, store: store)
        defer { owner.stop() }
        try await owner.connect(input: "https://one.example")
        try await eventually { owner.deviceGrant != nil }
        let fresh = try XCTUnwrap(owner.deviceGrant)
        let result = try await owner.enrollmentStatus(for: fresh)
        XCTAssertEqual(result.outcome, .succeeded)
        XCTAssertTrue(result.trusted)
        XCTAssertNil(owner.enrollmentReceipt)
        XCTAssertEqual(posts, 1)
        XCTAssertEqual(reads, 1)
        XCTAssertNil(owner.pinProfile, "server trust alone cannot opt in to local sign-in")
        try await owner.enablePINSignIn(for: fresh)
        let choice = try XCTUnwrap(owner.pinProfile)
        XCTAssertEqual(choice.username, "alice")
        try await owner.logout()
        XCTAssertNil(owner.deviceGrant)
        XCTAssertTrue(owner.session.state.needsSignIn)
        let nonce = Data(repeating: 2, count: 32)
        let id = UUID()
        fixture.deviceExchange = { [weak fixture, self] request in
            guard request.path.hasPrefix(pinLogin) else { return nil }
            XCTAssertNil(request.headers["Authorization"])
            XCTAssertEqual(request.method, "POST")
            if request.path == pinLogin + "/challenge" {
                let body = try JSONDecoder().decode([String: String].self, from: XCTUnwrap(request.body))
                XCTAssertEqual(body, ["device_id": grant.deviceSessionID.deviceWireID])
                return try answer(["challenge_id": id.deviceWireID, "nonce": nonce.base64EncodedString(),
                                   "pin_salt": pin.salt, "expires_in_secs": 120])
            }
            try proof(request, grant: fresh, challenge: id, nonce: nonce, publicKey: key)
            return try NativeExchange(body: XCTUnwrap(fixture).pinCredentials("alice"), status: 200, headers: [:])
        }
        try await owner.login(pin: "2580", profile: choice)
        try await eventually { owner.session.state.identity?.scope == .playback }
        XCTAssertNil(owner.deviceGrant)
        XCTAssertEqual(owner.session.state.identity?.deviceID, grant.deviceID)
        let count = fixture.product.count
        let refused = try await owner.send(NativeRequest(.post, path: "api/v1/auth/tv/review"))
        XCTAssertEqual(refused.status, 403)
        XCTAssertEqual(fixture.product.count, count)
        do { try await owner.rememberDevice(password: "fixture"); XCTFail("PIN session gained trust") }
        catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }
        try await owner.logout()
        try await owner.login(username: "bob", password: "fixture")
        try await eventually { owner.deviceGrant != nil }
        XCTAssertNil(owner.pinProfile)
        try await owner.logout()
        do { try await owner.login(pin: "2580", profile: choice); XCTFail("stale profile accepted") }
        catch { XCTAssertEqual(error as? NativePINFailure, .stale) }
        XCTAssertEqual(fixture.product.filter { $0.path == pinLogin }.count, 1)
    }

    func testViewingLoginKeepsScopeThroughRefreshAndRelaunchAndRejectsAnotherServerUUID() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let owner = try started(fixture, store: store)
        try await signIn(owner, "alice")
        try await owner.rememberDevice(password: "fixture")
        try await eventually { owner.deviceGrant != nil }
        let grant = try XCTUnwrap(owner.deviceGrant)
        let profile = NativePINProfile(grant: grant, username: "alice")
        try owner.savePIN(profile, grant: grant)
        let passwordLogin = try XCTUnwrap(owner.session.state.identity?.loginGeneration)
        try await owner.logout()
        let challenge = EnrollmentFixture(grant: grant)
        fixture.deviceExchange = { [weak fixture, self] request in
            if request.path == pinLogin + "/challenge" {
                return try answer(["challenge_id": UUID().deviceWireID, "expires_in_secs": 120,
                                   "nonce": Data(repeating: 3, count: 32).base64EncodedString(), "pin_salt": challenge.salt])
            }
            guard request.path == pinLogin, let fixture else { return nil }
            return try NativeExchange(body: fixture.pinCredentials("alice"), status: 200, headers: [:])
        }
        try await owner.login(pin: "2580", profile: profile)
        try await eventually { owner.session.state.identity?.scope == .playback }
        let pinGeneration = try XCTUnwrap(owner.session.state.identity?.loginGeneration)
        XCTAssertNotEqual(pinGeneration, passwordLogin)
        fixture.rejected = ["access-alice-3"]
        let response = try await owner.send(NativeRequest(path: "api/v1/users/me"))
        XCTAssertEqual(response.status, 200)
        XCTAssertEqual(fixture.refreshCount, 1)
        try await eventually { owner.session.state.identity?.scope == .playback }
        XCTAssertEqual(owner.session.state.identity?.loginGeneration, pinGeneration)
        XCTAssertNil(owner.deviceGrant)
        owner.stop()

        let restored = try started(fixture, store: store)
        try await restored.connect(input: "https://one.example")
        try await eventually { restored.session.state.identity?.scope == .playback }
        XCTAssertNil(restored.deviceGrant)
        XCTAssertEqual(restored.session.state.identity?.loginGeneration, pinGeneration)
        XCTAssertEqual(restored.pinProfile, profile)
        let count = fixture.product.count
        let denied = try await restored.send(NativeRequest(.post, path: "api/v1/watch/commands"))
        XCTAssertEqual(denied.status, 403)
        XCTAssertEqual(fixture.product.count, count)
        restored.stop()

        // Same endpoint and account, but access comes from a different server.
        fixture.verifiedServerID = UUID().deviceWireID
        let changed = try started(fixture, store: store)
        defer { changed.stop() }
        try await changed.connect(input: "https://one.example")
        try await eventually {
            if case .failed = changed.session.state { return true }
            return changed.session.state.needsSignIn
        }
        XCTAssertNil(changed.session.state.identity)
        XCTAssertNil(changed.deviceGrant)
        do {
            _ = try await changed.send(NativeRequest(path: "api/v1/users/me"))
            XCTFail("unverified access reached a product request")
        } catch {}
        XCTAssertEqual(fixture.product.count, count)
    }

    func testCancellingPINReconnectReturnsToSignInWithoutDisturbingANewerDial() async throws {
        for switchServer in [false, true] {
            let fixture = SessionAPIFixture()
            let owner = try started(fixture)
            defer {
                for reply in fixture.heldRoutes { reply.resume() }
                owner.stop()
            }
            try await signIn(owner, "alice")
            let grant = try XCTUnwrap(owner.deviceGrant)
            let profile = NativePINProfile(grant: grant, username: "alice")
            try owner.savePIN(profile, grant: grant)
            try await owner.logout()
            let requests = fixture.product.count
            fixture.holdRoutes = true
            let attempt = Task { try await owner.login(pin: "2580", profile: profile) }
            try await eventually { fixture.heldRoutes.count == 1 }
            attempt.cancel()
            let next: Task<Void, any Error>?
            if switchServer {
                next = Task { try await owner.connect(input: "https://two.example") }
                try await eventually { fixture.heldRoutes.count == 2 }
            } else { next = nil }
            fixture.heldRoutes.removeFirst().resume()
            do { try await attempt.value; XCTFail("Cancelled PIN sign-in succeeded") }
            catch { XCTAssertTrue(error is CancellationError) }
            XCTAssertEqual(fixture.product.count, requests, "Cancellation must precede any challenge")
            XCTAssertNil(owner.deviceGrant)
            fixture.holdRoutes = false
            if let next {
                XCTAssertEqual(owner.session.state, .connecting(server: nil), "A late reply retired the new dial")
                fixture.heldRoutes.removeFirst().resume()
                try await next.value
                try await eventually { owner.session.state.needsSignIn }
                XCTAssertNotEqual(owner.session.state.server, grant.server)
                XCTAssertNil(owner.pinProfile)
            } else {
                XCTAssertEqual(owner.session.state, .signedOut(server: grant.server, reason: .signedOut),
                               "Cancelling reconnect must restore the sign-in screen")
                XCTAssertNil(fixture.profile)
                XCTAssertEqual(owner.pinProfile, profile)
                try await owner.login(username: "bob", password: "fixture")
                try await eventually { owner.session.state.identity?.account == SessionAPIFixture.account("bob") }
                XCTAssertNil(owner.pinProfile)
            }
        }
    }

    func testInterruptedSignOutRetiresTheLoginWithoutDiscardingThePINChoice() async throws {
        enum Interruption: Equatable { case cancel, pathChange, differentServer }
        for change in [Interruption.cancel, .pathChange, .differentServer] {
            let fixture = SessionAPIFixture()
            let store = MemorySecretStore()
            let owner = try started(fixture, store: store)
            defer {
                for reply in fixture.heldRoutes { reply.resume() }
                owner.stop()
            }
            try await signIn(owner, "alice")
            let grant = try XCTUnwrap(owner.deviceGrant)
            let profile = NativePINProfile(grant: grant, username: "alice")
            try owner.savePIN(profile, grant: grant)
            let requests = fixture.product.count
            fixture.holdRoutes = true
            if change == .differentServer { fixture.routeOverride = "https://two.example" }
            let logout = Task { try await owner.logout() }
            try await eventually { fixture.heldRoutes.count == 1 }
            XCTAssertNil(owner.deviceGrant)
            fixture.holdRoutes = false
            fixture.routeOverride = nil
            switch change {
            case .cancel: logout.cancel()
            case .pathChange:
                owner.networkChanged(.unavailable)
                owner.networkChanged(.changed)
                owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
                try await settle()
            case .differentServer: break
            }
            fixture.heldRoutes.removeFirst().resume()
            do {
                try await logout.value
                XCTAssertEqual(change, .pathChange)
            } catch {
                switch change {
                case .cancel: XCTAssertTrue(error is CancellationError)
                case .pathChange: XCTFail("A path update interrupted sign-out")
                case .differentServer: break
                }
            }
            XCTAssertEqual(fixture.count("api/v1/auth/logout"), change == .pathChange ? 1 : 0)
            XCTAssertNil(fixture.profile)
            XCTAssertEqual(owner.session.state, .signedOut(server: grant.server, reason: .signedOut))
            XCTAssertEqual(owner.pinProfile, profile)
            XCTAssertNil(owner.deviceGrant)
            owner.stop()
            let restarted = try started(fixture, store: store)
            defer { restarted.stop() }
            try await restarted.reconnect()
            try await eventually { restarted.session.state.needsSignIn }
            XCTAssertEqual(restarted.pinProfile, profile)
            XCTAssertNil(restarted.deviceGrant)
            XCTAssertEqual(fixture.product.count, requests)
        }
    }

    func testUnlockAfterInterruptedSignOutCannotRestoreThePreviousLogin() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let owner = try started(fixture, store: store)
        defer { store.fail(nil); owner.stop() }
        try await signIn(owner, "alice")
        let grant = try XCTUnwrap(owner.deviceGrant)
        let profile = NativePINProfile(grant: grant, username: "alice")
        try owner.savePIN(profile, grant: grant)
        let validations = fixture.count("api/v1/users/me")
        store.fail(.unavailable(-25308))
        fixture.routeOverride = "https://two.example"
        do { try await owner.logout(); XCTFail("Storage failure was hidden") }
        catch { XCTAssertTrue(error is SecretStoreError) }
        XCTAssertEqual(owner.session.state, .failed(.secureStorageUnavailable))
        XCTAssertNil(owner.deviceGrant)
        XCTAssertEqual(fixture.count("api/v1/auth/logout"), 0)

        // The old login would still validate on this server. The next
        // foreground recovery must retire it before trying to use it.
        fixture.routeOverride = nil
        store.fail(nil)
        owner.applicationEvent(.protectedDataAvailable)
        try await eventually { owner.session.state.identity != nil || owner.session.state.needsSignIn }
        XCTAssertTrue(owner.session.state.needsSignIn)
        XCTAssertNil(owner.deviceGrant)
        XCTAssertEqual(owner.pinProfile, profile)
        XCTAssertEqual(fixture.count("api/v1/users/me"), validations)
    }

    func testRestartAfterInterruptedLocalAndServerSignOutDropsOnlyThatLogin() async throws {
        let fixture = SessionAPIFixture()
        let store = MemorySecretStore()
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let first = try started(fixture, store: store, removalDirectory: folder)
        try await signIn(first, "alice")
        let original = try XCTUnwrap(first.deviceGrant)
        let profile = NativePINProfile(grant: original, username: "alice")
        try first.savePIN(profile, grant: original)
        let validations = fixture.count("api/v1/users/me")
        store.fail(.unavailable(-25308))
        fixture.routeOverride = "https://two.example"
        do { try await first.logout(); XCTFail("Storage failure was hidden") }
        catch { XCTAssertTrue(error is SecretStoreError) }
        first.stop()
        XCTAssertEqual(fixture.count("api/v1/auth/logout"), 0)

        let files = try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
        XCTAssertEqual(files.count, 1)
        let file = try XCTUnwrap(files.first)
        let id = try XCTUnwrap(UUID(uuidString: file.lastPathComponent))
        XCTAssertFalse([original.deviceID, original.deviceSessionID, original.account, original.serverID].contains(id))
        XCTAssertTrue(try Data(contentsOf: file).isEmpty)
        #if canImport(Darwin)
        XCTAssertEqual(try folder.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
        #endif

        // Foreground recovery never ran in the original process.
        store.fail(nil)
        fixture.routeOverride = nil
        let restarted = try started(fixture, store: store, removalDirectory: folder)
        try await restarted.reconnect()
        try await eventually { restarted.session.state.identity != nil || restarted.session.state.needsSignIn }
        XCTAssertNil(restarted.deviceGrant)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        XCTAssertEqual(fixture.count("api/v1/users/me"), validations)
        XCTAssertEqual(restarted.pinProfile, profile)
        guard restarted.session.state.needsSignIn else { return XCTFail("Retired session was restored") }
        try await restarted.login(username: "alice", password: "fixture")
        try await eventually { restarted.deviceGrant != nil }
        XCTAssertEqual(restarted.deviceGrant?.deviceID, original.deviceID)
        restarted.stop()

        let again = try started(fixture, store: store, removalDirectory: folder)
        defer { again.stop() }
        try await again.reconnect()
        try await eventually { again.session.state.identity != nil || again.session.state.needsSignIn }
        XCTAssertEqual(again.deviceGrant?.account, original.account)
    }

    func testInterruptedPINLoginCannotPublishAfterCancellationOrIdentityChange() async throws {
        enum Change { case cancel, forget, logout, switchAccount }
        for change in [Change.cancel, .forget, .logout, .switchAccount] {
            let fixture = SessionAPIFixture()
            let owner = try started(fixture)
            defer { owner.stop() }
            try await signIn(owner, "alice")
            try await owner.rememberDevice(password: "fixture")
            try await eventually { owner.deviceGrant != nil }
            let grant = try XCTUnwrap(owner.deviceGrant)
            let profile = NativePINProfile(grant: grant, username: "alice")
            try owner.savePIN(profile, grant: grant)
            try await owner.logout()

            let waitForProof = change == .logout || change == .switchAccount
            let pin = EnrollmentFixture(grant: grant)
            fixture.deviceExchange = { [weak fixture, self] request in
                guard request.path.hasPrefix(pinLogin), let fixture else { return nil }
                let isProof = request.path == pinLogin
                if isProof == waitForProof {
                    // The simulated server ignores cancellation and answers anyway.
                    try await withCheckedThrowingContinuation { fixture.gate = $0 }
                }
                if !isProof {
                    return try answer(["challenge_id": UUID().deviceWireID, "expires_in_secs": 120,
                                       "nonce": Data(repeating: 2, count: 32).base64EncodedString(), "pin_salt": pin.salt])
                }
                return try NativeExchange(body: fixture.pinCredentials("alice"), status: 200, headers: [:])
            }
            let attempt = Task { try await owner.login(pin: "2580", profile: profile) }
            try await eventually { fixture.gate != nil }
            switch change {
            case .cancel: attempt.cancel()
            case .forget: try owner.forgetPIN(profile)
            case .logout: try await owner.logout()
            case .switchAccount: try await owner.login(username: "bob", password: "fixture")
            }
            fixture.complete()
            do { try await attempt.value; XCTFail("retired PIN login succeeded") }
            catch {
                if change == .cancel { XCTAssertTrue(error is CancellationError) }
                if change == .forget { XCTAssertEqual(error as? NativePINFailure, .stale) }
            }
            XCTAssertEqual(fixture.product.filter { $0.path == pinLogin }.count, waitForProof ? 1 : 0)
            if change == .switchAccount {
                try await eventually { owner.deviceGrant?.account.deviceWireID == SessionAPIFixture.account("bob") }
                XCTAssertNil(owner.pinProfile)
            } else {
                XCTAssertNil(owner.session.state.identity)
                XCTAssertNil(owner.deviceGrant)
            }
        }
    }

    func testTVReviewRequiresAnUnambiguousSignedInAccount() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let grant = try XCTUnwrap(owner.deviceGrant)
        for username in ["\u{200b} ", "One\u{2028}Two", "One\u{202E}Two"] {
            fixture.deviceExchange = { [self] request in
                guard request.path == "api/v1/users/me" else { return nil }
                return try answer(["id": grant.account.deviceWireID, "username": username])
            }
            do { _ = try await owner.deviceAccountName(for: grant); XCTFail("accepted an ambiguous account label") }
            catch { XCTAssertEqual(error as? NativeRequestError, .undecodable) }
        }
    }

    /// Go through the real owner, including preparation of the public and
    /// authenticated requests. Receiving a code sends nothing on its own.
    func testTVReviewUsesPublicCapabilitiesAndDecidesOnceOnTheVerifiedLogin() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        try await owner.rememberDevice(password: "fixture")
        try await eventually { owner.deviceGrant != nil }
        let grant = try XCTUnwrap(owner.deviceGrant)
        let tv = TVFixture(grant: grant, wall: Date())
        let start = fixture.product.count
        fixture.deviceExchange = { request in
            guard request.path.hasPrefix("api/v1/auth/tv/") else { return nil }
            let reply = try tv.response(to: request.path)
            return NativeExchange(body: reply.body, status: reply.status, headers: ["content-type": "application/json"])
        }
        let log = NativeDiagnostics(build: .init(version: nil, build: nil, osMajor: 17))
        let approval = try owner.tvApproval(link: XCTUnwrap(NativeTVLink(tv.link)))
        approval.diagnostics = log
        XCTAssertEqual(fixture.product.count, start)
        approval.requestReview(tv.code)
        try await eventually { approval.step != .loading }
        XCTAssertEqual(approval.details?.account, "alice")
        XCTAssertEqual(approval.details?.device, tv.deviceName)
        XCTAssertEqual(approval.step, .review)
        approval.decide(approve: true)
        approval.decide(approve: false)
        try await eventually { approval.step != .submitting }
        XCTAssertEqual(approval.step, .approved)
        XCTAssertNil(approval.details)

        let sent = Array(fixture.product.dropFirst(start))
        XCTAssertEqual(sent.map(\.path), ["api/v1/auth/tv/capabilities", "api/v1/users/me", "api/v1/auth/tv/review",
                                         "api/v1/auth/tv/requests/\(tv.id)/decision"])
        XCTAssertEqual(sent.map(\.method), ["GET", "GET", "POST", "POST"])
        XCTAssertTrue(sent.allSatisfy { $0.query.isEmpty && $0.headers["User-Agent"] == "FerrexIOS/1" })
        XCTAssertTrue(fixture.limits.dropFirst(start).allSatisfy { $0 == 65_536 })
        XCTAssertNil(try XCTUnwrap(sent.first).headers["Authorization"])
        XCTAssertTrue(sent.dropFirst().allSatisfy { $0.headers["Authorization"] == "Bearer access-alice-2" })
        let decision = try XCTUnwrap(sent.last?.body)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: decision) as? [String: Any])
        XCTAssertEqual(object["approve"] as? Bool, true)
        XCTAssertEqual(object["review_handle"] as? String, tv.handle)
        XCTAssertEqual(object["request_digest"] as? String, tv.digest)
        let archive = try log.snapshot().archive()
        for value in [tv.handle, tv.digest, tv.link, tv.code, tv.id, tv.deviceName, grant.account.deviceWireID,
                      "alice", "access-alice-2", grant.server] {
            XCTAssertNil(archive.range(of: Data(value.utf8)))
        }
    }

    func testDeviceActionsCannotRetryOn401OrFinishAcrossALoginChange() async throws {
        let fixture = SessionAPIFixture()
        let owner = try started(fixture)
        defer { owner.stop() }
        try await signIn(owner, "alice")
        let grant = try XCTUnwrap(owner.deviceGrant)
        fixture.rejected = ["access-alice-1"]
        do { _ = try await owner.enrollmentStatus(for: grant); XCTFail("accepted refused status") }
        catch { XCTAssertEqual(error as? NativePINFailure, .passwordRequired) }
        XCTAssertEqual(fixture.refreshCount, 0)
        fixture.rejected = []
        let request = Task { try await owner.sendDeviceRequest(NativeRequest(path: fixture.gatePath), for: grant) }
        try await eventually { fixture.gate != nil }
        try await owner.login(username: "bob", password: "fixture")
        fixture.complete()
        do { _ = try await request.value; XCTFail("late answer crossed accounts") } catch { }
        try await eventually { owner.deviceGrant?.account != nil }
        let count = fixture.product.count
        do { _ = try await owner.enrollmentStatus(for: grant); XCTFail("sent with an old grant") }
        catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        XCTAssertEqual(fixture.product.count, count)
        XCTAssertNotEqual(owner.deviceGrant?.account, grant.account)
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
    private func started(_ fixture: SessionAPIFixture, store: MemorySecretStore = MemorySecretStore(),
                         removalDirectory: URL? = nil) throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, identity: identity,
            removalDirectory: removalDirectory)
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
