import Foundation
import FerrexFoundation

/// Why sign-in did not complete, as the sign-in screen says it.
///
/// Status copy follows Android's password login (`AuthManager`) and the
/// server's `map_auth_error`: 401 wrong credentials, 403 a device the server
/// will not authenticate, 404 an unknown account, 429 too many attempts.
public enum SessionSignInProblem: Error, Equatable, Sendable {
    /// Username or password is empty; nothing was sent.
    case missingCredentials
    case invalidDeviceName
    case pin(NativePINFailure)
    /// The server refused the sign-in with this HTTP status.
    case refused(status: Int)
    /// No answer arrived.
    case unreachable
    /// The answer was not a complete, full-scope, device-bound session.
    case invalidResponse
    /// Remembering this device was answered for another account; nothing changed.
    case accountMismatch
    /// Signing in after a sign-out reconnects first, and that failed.
    case connection(NativeConnectionFailure)
    /// The sign-in could not be saved on this device.
    case secureStorageUnavailable
    /// A newer session replaced this sign-in before it finished.
    case notCurrent

    /// A refusal `login` or `rememberDevice` threw.
    public init(_ failure: NativeSignInFailure) {
        switch failure {
        case .invalidDeviceName: self = .invalidDeviceName
        case .refused(let status): self = .refused(status: status)
        case .unreachable: self = .unreachable
        case .invalidResponse: self = .invalidResponse
        case .accountMismatch: self = .accountMismatch
        }
    }

    /// A connection failure from the reconnect a sign-in after sign-out starts.
    public init(_ failure: NativeSessionFailure) {
        switch failure {
        case .connection(let reason): self = .connection(reason)
        case .secureStorageUnavailable: self = .secureStorageUnavailable
        default: self = .notCurrent
        }
    }

    /// Any error a sign-in threw. The live runtime translates the owner's
    /// errors with this, so the session model only ever sees this type.
    /// Cancelled and superseded sign-ins are `.notCurrent`.
    public init(signInError error: any Error) {
        switch error {
        case let problem as SessionSignInProblem: self = problem
        case let failure as NativeSignInFailure: self = SessionSignInProblem(failure)
        case let failure as NativeSessionFailure: self = SessionSignInProblem(failure)
        case let failure as SessionVault.Failure: self = failure == .stale ? .notCurrent : .secureStorageUnavailable
        case is SecretStoreError: self = .secureStorageUnavailable
        default: self = .notCurrent
        }
    }

    public var message: String {
        switch self {
        case .pin(let failure): return failure.message
        case .invalidDeviceName: return "Use a device name up to 128 characters on one line."
        case .missingCredentials: return "Enter a username and password."
        case .refused(401): return "The username or password was not accepted."
        case .refused(403): return "This device is not eligible for authentication on that server."
        case .refused(404): return "That account is not available on this server."
        case .refused(428): return "Enter your authenticator or recovery code."
        case .refused(429): return "Too many sign-in attempts. Wait a moment, then try again."
        case .refused: return "Sign in failed."
        case .unreachable: return "The server did not answer. Check your connection, then try again."
        case .invalidResponse: return "The server's answer could not be used. Try again."
        case .accountMismatch: return "The server answered for another account. Nothing changed."
        case .connection(let failure): return SessionConnectionProblem.message(for: failure)
        case .secureStorageUnavailable: return "This iPhone could not save the sign-in. Unlock it, then try again."
        case .notCurrent: return "Sign-in request is no longer current."
        }
    }
}

/// Why a sign-out did not finish cleanly.
public enum SessionSignOutProblem: Error, Equatable, Sendable {
    /// The local sign-in could not be cleared on this device; the owner
    /// publishes `.failed(.secureStorageUnavailable)` and keeps no access.
    case secureStorageUnavailable
    /// The local session is gone, but the server did not confirm revoking it.
    case serverUnconfirmed
    /// Another session operation replaced the sign-out.
    case notCurrent

    /// Any error `logout` threw. The live runtime translates the owner's
    /// errors with this, so the session model only ever sees this type.
    public init(signOutError error: any Error) {
        switch error {
        case let problem as SessionSignOutProblem: self = problem
        case is SecretStoreError: self = .secureStorageUnavailable
        case let failure as SessionVault.Failure: self = failure == .stale ? .notCurrent : .secureStorageUnavailable
        case is CancellationError, is PlaybackTransportError: self = .notCurrent
        default: self = .serverUnconfirmed
        }
    }
}
