import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexClient
@testable import FerrexFoundation

@MainActor
final class TestPhone: SessionPhone {
    var deviceGrant: NativeDeviceGrant?
    var pinProfile: NativePINProfile?
    var needsPassword = true
    var renewed: NativeDeviceGrant?
    var remembered = 0
    var enrolled = 0
    var checked = 0
    var logins = 0
    var trusted = false
    var checkError: NativePINFailure?
    var checkWait: CheckedContinuation<Void, Never>?
    var delay = false
    var setups = 0
    var setupReply: TvSetupUpdate?
    var approvalRequests = 0
    let initial = NativeDeviceGrant(server: "fixture", serverID: UUID(), account: UUID(), deviceSessionID: UUID(),
                                    deviceID: UUID(), sessionID: UUID(), operation: UUID(), epoch: 1, policyRevision: 1)

    init() { deviceGrant = initial }

    func replacement(account: UUID? = nil) -> NativeDeviceGrant {
        NativeDeviceGrant(server: initial.server, serverID: initial.serverID, account: account ?? initial.account,
                          deviceSessionID: UUID(), deviceID: initial.deviceID, sessionID: UUID(), operation: UUID(),
                          epoch: 2, policyRevision: 1)
    }

    var playerSignInURL: URL?
    func rememberDevice(password: String, code: NativeSignInCode?) async throws {
        remembered += 1
        needsPassword = false
        deviceGrant = renewed
    }

    func enrollmentStatus(for grant: NativeDeviceGrant, currentPhoneOnly: Bool) async throws -> NativeEnrollmentStatus {
        checked += 1
        if delay { await withCheckedContinuation { checkWait = $0 } }
        if needsPassword { throw NativePINFailure.passwordRequired }
        if let checkError, !currentPhoneOnly { throw checkError }
        return try status(grant)
    }

    func enrollPIN(_ pin: String, confirmation: String, status: NativeEnrollmentStatus,
                   for grant: NativeDeviceGrant) async throws -> NativeEnrollmentStatus {
        enrolled += 1
        trusted = true
        throw NativePINFailure.unconfirmed
    }

    func enablePINSignIn(for grant: NativeDeviceGrant) async throws {
        pinProfile = NativePINProfile(grant: grant, username: "fixture-name")
    }
    func forgetPIN(_ profile: NativePINProfile) throws { pinProfile = nil }
    func login(pin: String, profile: NativePINProfile) async throws {
        logins += 1
        throw NativePINFailure.refused(401)
    }
    func status(_ grant: NativeDeviceGrant) throws -> NativeEnrollmentStatus {
        let body: [String: Any] = [
            "server_id": grant.serverID.deviceWireID, "session_id": grant.sessionID.deviceWireID,
            "user_id": grant.account.deviceWireID, "device_id": grant.deviceSessionID.deviceWireID,
            "account_has_pin": trusted, "trusted": trusted, "remaining_attempts": 4,
            "pin_policy": ["min_length": 4, "max_length": 8, "require_numeric": true,
                           "reject_repeated_digits": true, "max_consecutive_identical": 2, "reject_sequential_digits": true],
        ]
        return try JSONDecoder().decode(NativeEnrollmentStatus.self, from: JSONSerialization.data(withJSONObject: body))
    }
}

@MainActor
final class PINSetupTests: XCTestCase {
    private func settle(_ model: PINSetupModel) async {
        for _ in 0..<200 where model.busy { await Task.yield() }
        XCTAssertFalse(model.busy)
    }

    func testSameAccountPasswordReplacementProofRecoveryAndSeparateOptIn() async throws {
        let phone = TestPhone()
        let setup = PINSetupModel(phone: phone, grant: phone.initial)
        phone.renewed = phone.replacement()
        setup.check()
        await settle(setup)
        XCTAssertEqual(setup.step, .password)
        setup.remember(password: "")
        XCTAssertFalse(setup.busy)
        setup.remember(password: "test")
        await settle(setup)
        let new = try XCTUnwrap(phone.renewed)
        XCTAssertEqual(setup.grant, new)
        XCTAssertEqual(setup.step, .status(try phone.status(new)))
        XCTAssertEqual(phone.remembered, 1)
        setup.submit(pin: "1122", confirmation: "1123")
        XCTAssertNotNil(setup.problem)
        XCTAssertEqual(phone.enrolled, 0)
        setup.submit(pin: "2580", confirmation: "2580")
        setup.submit(pin: "2580", confirmation: "2580")
        await settle(setup)
        XCTAssertEqual(setup.step, .recovery(missingReceipt: false))
        setup.submit(pin: "2580", confirmation: "2580")
        phone.checkError = .missingReceipt
        setup.check()
        await settle(setup)
        XCTAssertEqual(setup.step, .recovery(missingReceipt: true))
        setup.check(currentPhoneOnly: true)
        await settle(setup)
        XCTAssertEqual(setup.step, .status(try phone.status(new)))
        XCTAssertEqual(phone.enrolled, 1)
        XCTAssertNil(phone.pinProfile)
        setup.enable()
        await settle(setup)
        XCTAssertEqual(setup.profile?.username, "fixture-name")
        setup.forget()
        XCTAssertNil(phone.pinProfile)
    }

    func testDifferentLoginCannotContinueEnrollmentOrReceiveOldPassword() async {
        let phone = TestPhone()
        let setup = PINSetupModel(phone: phone, grant: phone.initial)
        setup.check()
        await settle(setup)
        setup.remember(password: "test")
        phone.deviceGrant = phone.replacement(account: UUID())
        await settle(setup)
        XCTAssertEqual(phone.remembered, 0)
        XCTAssertFalse(setup.follows(.expired(server: phone.initial.server)))
        XCTAssertEqual(phone.checked, 1)
    }

    func testCancelledResponseCannotReopenPINSetup() async {
        let phone = TestPhone()
        phone.delay = true
        let integrations = ClientIntegrations(phone: phone)
        integrations.openPINSetup()
        guard case .pin(let setup) = integrations.panel else { return XCTFail("no setup") }
        for _ in 0..<200 where phone.checkWait == nil { await Task.yield() }
        XCTAssertNotNil(phone.checkWait)
        integrations.follow(.signedOut(server: phone.initial.server, reason: .signedOut))
        phone.checkWait?.resume()
        await Task.yield()
        XCTAssertNil(integrations.panel)
        XCTAssertFalse(setup.busy)
        XCTAssertEqual(setup.step, .checking)
        setup.check()
        XCTAssertEqual(phone.checked, 1)
    }

    func testPINSignInNeedsCurrentChoiceAndCannotFallBackToPassword() async throws {
        let phone = TestPhone()
        try await phone.enablePINSignIn(for: phone.initial)
        let profile = try XCTUnwrap(phone.pinProfile)
        phone.deviceGrant = nil
        let runtime = FakeSessionRuntime(state: .signedOut(server: "fixture", reason: .noSession))
        runtime.phone = phone
        let session = SessionModel(runtime: runtime)
        let stale = try XCTUnwrap(session.submitSignIn(on: "fixture") {
            await $0.signIn(pin: "2580", profile: profile)
        })
        runtime.publish(.signedOut(server: "other", reason: .changedServer))
        runtime.publish(.signedOut(server: "fixture", reason: .noSession))
        await stale.value
        XCTAssertEqual(phone.logins, 0)
        await session.signIn(pin: "2580", profile: profile)
        XCTAssertEqual(session.signInProblem, .pin(.refused(401)))
        XCTAssertFalse(session.isBusy)
        session.forgetPIN(profile)
        XCTAssertNil(session.pinProfile)
        await session.signIn(pin: "2580", profile: profile)
        XCTAssertEqual(phone.logins, 1)
        XCTAssertTrue(runtime.passwords.isEmpty)
    }
}
