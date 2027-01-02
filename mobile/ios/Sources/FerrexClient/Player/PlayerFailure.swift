import Foundation
import FerrexFoundation

/// Why the player stopped, as it says so. Rust's copy is shown verbatim
/// where Rust owns it (play intent); the rest follows Android's
/// `PlaybackFailureMapper` wording, so both apps say the same thing.
/// Every panel offers Close; `retries` adds Retry.
enum PlayerFailure: Hashable, Sendable {
    /// Rust's launch gate or play intent refused, or the server knows of
    /// nothing here that shows the file, with their copy.
    case refused(String)
    /// The launch gate is closed while there is no connection, with Rust's copy.
    case offline(String)
    /// The server does not have a film go on that has played, or has too much
    /// to do for another one, with its copy.
    case ended(String)
    /// A system proxy or VPN is on while the direct route is in use.
    case proxyIsolation
    /// This account may see films, but not play them.
    case notAllowed
    /// The ticket was refused with 401.
    case signInExpired
    /// The ticket was refused with 403.
    case accessRefused
    /// The ticket was refused with 404.
    case missingFile
    /// The ticket was refused with 410.
    case gone
    /// Another refusal of the ticket or of the stream.
    case refusedStatus(Int)
    /// Nobody answered when the player asked for the ticket or the stream.
    case network
    /// What the server makes of the film is still too much for the connection.
    case tooSlow
    /// The stream stopped after it had played, at this position.
    case streamLost(positionSeconds: Double?)
    /// No engine on this device plays the file.
    case unplayable(detail: String?)
    /// The media grant lapsed and could not be renewed.
    case accessLapsed
    /// Something else stopped it before it played.
    case failed

    var message: String {
        switch self {
        case .refused(let copy), .offline(let copy), .ended(let copy): copy
        case .proxyIsolation:
            "A proxy or VPN is on, so direct playback can't keep the stream private. Turn it off, or connect over HTTPS."
        case .notAllowed: "This account may not play films. An administrator of this server can allow it."
        case .signInExpired: "Sign-in expired. Retry playback with a fresh ticket, or sign in again."
        case .accessRefused: "Sign-in expired or access was refused. Retry playback, or sign in again."
        case .missingFile:
            "The media file is missing on the server. Retry after the library is available, change server, or sign out."
        case .gone:
            "This media is no longer available on the server. Retry after the library cache refreshes, change server, or sign out."
        case .refusedStatus(let status): "Playback failed with HTTP \(status)."
        case .network: "Network unavailable while preparing playback."
        case .tooSlow: "The connection is too slow for this film."
        case .streamLost(let position):
            position.map { "Playback stopped. Retry to continue from \(PlayerClock.label($0))." }
                ?? "Playback stopped. Retry to continue."
        case .unplayable(let detail):
            detail.map { "This device can't play this file (\($0))." } ?? "This device can't play this file."
        case .accessLapsed: "Playback access lapsed. Retry."
        case .failed: "Playback failed unexpectedly."
        }
    }

    /// Retry restarts the same item: from where it stopped, or its start.
    var retries: Bool {
        switch self {
        case .refused, .notAllowed, .missingFile, .gone, .unplayable: false
        default: true
        }
    }

    /// The server is away. An answer of its own, whatever it says, is none of these.
    var isAbsence: Bool {
        switch self {
        case .offline, .network: true
        default: false
        }
    }

    /// An admission refusal thrown by `NativeAuthorityOwner.play`; nil for a
    /// superseded request (another play, a close, the session's end), which
    /// the player follows from the owner's playback instead.
    init?(admission error: any Error, detail: String?) {
        switch error {
        case PlaybackTransportError.proxyIsolationUnavailable: self = .proxyIsolation
        case PlaybackTransportError.notAllowed: self = .notAllowed
        case PlaybackTransportError.ticketRefused(let status):
            switch status {
            case 401: self = .signInExpired
            case 403: self = .accessRefused
            case 404: self = .missingFile
            case 410: self = .gone
            default: self = .refusedStatus(status)
            }
        case PlaybackTransportError.streamRefused(let status): self = .refusedStatus(status)
        case PlaybackTransportError.ticketUnavailable: self = .network
        case PlaybackTransportError.tooSlow: self = .tooSlow
        case PlaybackTransportError.streamFailed: self = .unplayable(detail: detail)
        case PlaybackTransportError.unsupported(let message): self = .refused(message)
        case PlaybackTransportError.busy(let message): self = .ended(message)
        case PlaybackTransportError.staleAuthority, is CancellationError: return nil
        default: self = .failed
        }
    }

    /// Why the owner stopped the item while the session stayed ready; nil
    /// for a parked item, which Play loads again.
    init?(stop: NativePlaybackStop, positionSeconds: Double?, detail: String?) {
        switch stop {
        case .parked: return nil
        case .grantLapsed: self = .accessLapsed
        case .streamFailed: self = .streamLost(positionSeconds: positionSeconds)
        case .unplayable: self = .unplayable(detail: detail)
        case .refused(let message, let again): self = again ? .ended(message) : .refused(message)
        case .pausedTooLong: self = .accessLapsed
        case .proxyIsolation: self = .proxyIsolation
        }
    }
}

/// Elapsed and remaining time as the player shows it.
enum PlayerClock {
    /// `m:ss`, or `h:mm:ss` from an hour.
    static func label(_ seconds: Double) -> String {
        let total = seconds.isFinite ? max(0, Int(seconds.rounded(.down))) : 0
        let hours = total / 3600
        let minutes = (total % 3600) / 60
        let rest = total % 60
        return hours > 0 ? String(format: "%d:%02d:%02d", hours, minutes, rest) : String(format: "%d:%02d", minutes, rest)
    }
}
