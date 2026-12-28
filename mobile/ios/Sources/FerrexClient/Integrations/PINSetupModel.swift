import Foundation
import FerrexFoundation
import Observation

/// Owns no raw input. A consuming operation is never retried by this model.
/// The owner saves its receipt before the network request and recovers on check.
@MainActor @Observable
final class PINSetupModel: Identifiable {
    nonisolated let id = UUID()
    enum Step: Equatable {
        case checking, password, remembering, verifyingLogin
        case status(NativeEnrollmentStatus)
        case recovery(missingReceipt: Bool)
    }

    private let phone: any SessionPhone
    private(set) var grant: NativeDeviceGrant
    private(set) var step: Step = .checking
    private(set) var problem: String?
    private(set) var busy = false
    private(set) var profile: NativePINProfile?
    @ObservationIgnored var diagnostics: NativeDiagnostics?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var cancelled = false

    init(phone: any SessionPhone, grant: NativeDeviceGrant) {
        self.phone = phone
        self.grant = grant
        self.profile = phone.pinProfile
    }

    func cancel() {
        cancelled = true
        task?.cancel()
        task = nil
        busy = false
        problem = nil
        profile = nil
        step = .checking
    }

    /// Allow only the expected password replacement to span a login. All
    /// other interruptions dismiss this sheet and drop its in-memory state.
    func follows(_ state: NativeSessionState) -> Bool {
        guard !cancelled else { return false }
        if phone.deviceGrant == grant, state.identity != nil { return true }
        guard step == .remembering || step == .verifyingLogin else { return false }
        switch state {
        case .authenticating(let server): return server == grant.server
        case .connecting(let server): return server == grant.server
        case .ready: return acceptRememberedLogin()
        default: return false
        }
    }

    private func acceptRememberedLogin() -> Bool {
        guard let renewed = phone.deviceGrant, renewed != grant, renewed.account == grant.account,
              renewed.server == grant.server, renewed.serverID == grant.serverID,
              renewed.deviceID == grant.deviceID else { return false }
        if step == .verifyingLogin {
            grant = renewed
            check()
        }
        return true
    }

    var playerSignInURL: URL? { phone.playerSignInURL }

    func remember(password: String, code: NativeSignInCode? = nil) {
        guard current, step == .password, !(code?.playerCode ?? password).isEmpty else { return }
        begin()
        step = .remembering
        task = Task { [weak self, phone, grant] in
            do {
                try Task.checkCancellation()
                guard phone.deviceGrant == grant else { throw NativePINFailure.stale }
                try await phone.rememberDevice(password: password, code: code)
                guard let self, !self.cancelled, !Task.isCancelled else { return }
                self.busy = false
                self.step = .verifyingLogin
                if phone.deviceGrant != nil, !self.acceptRememberedLogin() {
                    self.failure(NativePINFailure.stale)
                }
            } catch {
                guard let self, !self.cancelled, !Task.isCancelled else { return }
                self.busy = false
                self.step = .password
                self.problem = SessionSignInProblem(signInError: error).message
            }
        }
    }

    func check(currentPhoneOnly: Bool = false) {
        guard current else { return }
        step = .checking
        perform { [phone, grant] in
            try await phone.enrollmentStatus(for: grant, currentPhoneOnly: currentPhoneOnly)
        }
    }

    func submit(pin: String, confirmation: String) {
        guard current, case .status(let status) = step, status.outcome != .pending,
              !(status.trusted && status.account_has_pin) else { return }
        do { try status.validateEntry(pin, confirmation: confirmation) }
        catch {
            problem = (error as? NativePINFailure)?.message ?? NativePINFailure.invalidPIN.message
            return
        }
        perform { [phone, grant] in
            try await phone.enrollPIN(pin, confirmation: confirmation, status: status, for: grant)
        }
    }

    func enable() {
        guard current, case .status(let status) = step, status.trusted, status.account_has_pin,
              status.outcome != .pending, !status.locked, profile == nil else { return }
        perform { [phone, grant] in
            try await phone.enablePINSignIn(for: grant)
            return status
        }
    }

    func forget() {
        guard current, let profile else { return }
        do {
            try phone.forgetPIN(profile)
            self.profile = nil
            problem = nil
        } catch { problem = "Couldn’t remove the saved choice. Unlock this phone and try again." }
    }

    private var current: Bool { !cancelled && !busy && phone.deviceGrant == grant }

    private func begin() {
        busy = true
        problem = nil
    }

    private func perform(_ operation: @escaping @MainActor () async throws -> NativeEnrollmentStatus) {
        begin()
        task = Task { [weak self, grant, phone] in
            do {
                try Task.checkCancellation()
                guard phone.deviceGrant == grant else { throw NativePINFailure.stale }
                let status = try await operation()
                guard let self, !self.cancelled, !Task.isCancelled, phone.deviceGrant == grant else { return }
                self.step = .status(status)
                self.profile = phone.pinProfile
                self.busy = false
            } catch {
                guard let self, !self.cancelled, !Task.isCancelled else { return }
                self.failure(error)
            }
        }
    }

    private func failure(_ error: any Error) {
        busy = false
        let failure = error as? NativePINFailure ?? .unavailable
        if failure == .passwordRequired {
            step = .password
        } else {
            diagnostics?.record(.pinRecovery)
            step = .recovery(missingReceipt: failure == .missingReceipt)
            problem = failure.message
        }
    }
}
