#if os(iOS)
import Foundation
import UIKit

/// Local decoder transport follows the same owner-issued ticket contract as
/// CookiePlaybackTransport. It has no independent login/refresh authority.
@MainActor
public final class LocalPlaybackTransport {
    public typealias TicketSource = @MainActor () async throws -> PlaybackCookieTicket
    public let engine: LocalPlaybackEngine
    public var onAuthorityLoss: (@MainActor (PlaybackTransportError) -> Void)?
    private var generation = UUID()
    private var acquisition = UUID()
    private var bytes: ScopedMediaByteSource?
    /// The access the decoder reads with now, for what the server keeps beside the film.
    private(set) var lease: PlaybackCookieLease?
    /// How much of what is loaded has come, in bytes.
    var received: UInt64? { bytes?.received }
    private let notifications = NativeNotificationSubscriptions()
    private var source: TicketSource?
    private var endpoint: URL?
    private var mediaID: UUID?
    private var authorization: (@Sendable () -> Bool)?
    private var pending: Task<PlaybackCookieTicket, Error>?
    private var preflight: Task<LocalMediaContainer, Error>?
    private var renewal: Task<Void, Never>?
    private var cutoff: Task<Void, Never>?
    private let clock = ContinuousClock()
    public init(engine: LocalPlaybackEngine) {
        self.engine = engine
        engine.onEnd = { [weak self] in self?.invalidate() }
        engine.onFailure = { [weak self] error in
            self?.invalidate()
            self?.onAuthorityLoss?(LocalPlaybackTransport.lost(error))
        }
    }
    /// Why the decoder stopped, for the owner: a revoked decoder lost its
    /// grant (`.renewalFailed`), bytes that could not be read are a lost
    /// stream (`.ticketUnavailable`), and anything else is the decoder
    /// refusing the stream (`.streamFailed`).
    private static func lost(_ error: LocalMediaError) -> PlaybackTransportError {
        switch error {
        case .revoked: .renewalFailed
        case .unreachable, .timedOut: .ticketUnavailable
        default: .streamFailed
        }
    }
    /// Production admission accepts only the shared owner's retained capability.
    ///
    /// Throws the ticket's typed refusals (`PlaybackTransportError.ticketRefused`,
    /// `.ticketUnavailable`), `.ticketUnavailable` too when the source's bytes
    /// cannot be read or no decoder is ready in time, `.streamFailed` only when
    /// the container sniff or the decoder refuses bytes it read (an unsupported
    /// file), and `.staleAuthority` or `.renewalFailed` otherwise. No raw
    /// decoder or URL error escapes.
    ///
    /// With a `clip` (in milliseconds) the decoder knows of nothing before or after it.
    public func replace(endpoint: NativeMediaEndpoint, container: LocalPlaybackEngine.Container? = nil,
                        clip: Range<UInt64>? = nil, ticketSource: @escaping TicketSource) async throws {
        let lifetime = endpoint.lifetime
        let url = try endpoint.resolve()
        let completed = try await replace(url: url, mediaID: endpoint.mediaID, container: container, clip: clip,
                                          authorization: { lifetime.isCurrent }) {
            _ = try endpoint.resolve()
            let ticket = try await ticketSource()
            _ = try endpoint.resolve()
            return ticket
        }
        do { _ = try endpoint.resolve() }
        catch {
            if generation == completed { invalidate() }
            throw error
        }
    }
    private func replace(url: URL, mediaID: UUID, container: LocalPlaybackEngine.Container?, clip: Range<UInt64>?,
                         authorization: @escaping @Sendable () -> Bool,
                         ticketSource: @escaping TicketSource) async throws -> UUID {
        invalidate()
        endpoint = url; self.mediaID = mediaID; source = ticketSource; self.authorization = authorization
        let attempt = generation
        let requestID = UUID()
        acquisition = requestID
        do {
            let (lease, deadline) = try await acquire(attempt, requestID)
            guard generation == attempt, authorization() else { throw PlaybackTransportError.staleAuthority }
            let bytes = try ScopedMediaByteSource(lease: lease, validUntil: deadline, authorization: authorization)
            self.bytes = bytes
            self.lease = lease
            notifications.append(NotificationCenter.default.addObserver(
                forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: nil
            ) { [weak bytes] _ in bytes?.conserveMemory() })
            let actualContainer: LocalMediaContainer
            if let container { actualContainer = container }
            else {
                let task = Task.detached { try await LocalMediaContainer.sniff(bytes) }
                preflight = task
                actualContainer = try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
                try Task.checkCancellation()
                guard generation == attempt, authorization() else { throw PlaybackTransportError.staleAuthority }
                preflight = nil
            }
            let preroll = PlaybackDiagnostics.shared.begin(.localPreroll, engine: .local)
            do {
                try await engine.prepare(source: bytes, container: actualContainer, validFor: clock.now.duration(to: deadline),
                                         clip: clip, authorization: authorization)
                guard generation == attempt, authorization() else { throw PlaybackTransportError.staleAuthority }
                preroll?.finish()
            } catch {
                if generation != attempt || !authorization() || error is CancellationError {
                    preroll?.finish(.cancelled)
                } else {
                    preroll?.finish((error as? LocalMediaError) == .timedOut ? .timedOut : .failed)
                }
                throw error
            }
            arm(deadline, attempt)
            return attempt
        } catch {
            if generation == attempt { invalidate(); onAuthorityLoss?(.renewalFailed) }
            throw Self.typed(error)
        }
    }
    /// Only typed, secret-free failures leave the transport.
    private static func typed(_ error: any Error) -> PlaybackTransportError {
        switch error {
        case let typed as PlaybackTransportError: return typed
        case let missing as PlaybackTicketUnavailable: return missing.atStart
        // Bytes that could not be read, or no decoder ready in time: asking
        // again may succeed, and nothing about the file was decided.
        case LocalMediaError.unreachable, LocalMediaError.timedOut: return .ticketUnavailable
        // The container sniff or the decoder refused the bytes it read.
        case LocalMediaError.invalidResponse, LocalMediaError.sourceChanged: return .streamFailed
        case LocalMediaError.revoked: return .staleAuthority
        default: return .renewalFailed
        }
    }
    private func acquire(_ attempt: UUID, _ requestID: UUID) async throws -> (PlaybackCookieLease, ContinuousClock.Instant) {
        guard let source, let endpoint, let mediaID, authorization?() == true else { throw PlaybackTransportError.staleAuthority }
        let started = clock.now
        let wall = Date()
        let task = Task { @MainActor in try await source() }
        pending = task
        let ticket = try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
        try Task.checkCancellation()
        guard generation == attempt, acquisition == requestID, authorization?() == true else { throw PlaybackTransportError.staleAuthority }
        pending = nil
        let lease = try PlaybackCookieLease(ticket: ticket, mediaID: mediaID, url: endpoint,
                                            requestStartedAt: wall, elapsed: started.duration(to: clock.now))
        return (lease, started.advanced(by: .seconds(ticket.expiresIn)))
    }
    public func renew() async throws { try await renew(retryable: false) }

    /// `retryable`: a ticket the server could not be asked for is rethrown
    /// without ending playback, for the scheduled renewal to ask again.
    private func renew(retryable: Bool) async throws {
        let attempt = generation
        let requestID = UUID()
        acquisition = requestID
        renewal?.cancel(); renewal = nil
        pending?.cancel()
        // The previous hard cutoff remains armed while acquisition is pending.
        // A separate request fence prevents overlapping renewal completions.
        do {
            guard let bytes else { throw PlaybackTransportError.staleAuthority }
            let (lease, deadline) = try await acquire(attempt, requestID)
            guard generation == attempt, acquisition == requestID, authorization?() == true else { throw PlaybackTransportError.staleAuthority }
            try bytes.renew(lease: lease, validUntil: deadline)
            self.lease = lease
            try engine.renew(validFor: clock.now.duration(to: deadline))
            arm(deadline, attempt)
        } catch {
            if retryable, error is PlaybackTicketUnavailable, generation == attempt, acquisition == requestID {
                // Nothing changed: the bytes, the decoder and the current
                // grant's cutoff stay as they were.
                throw error
            }
            if generation == attempt, acquisition == requestID { invalidate(); onAuthorityLoss?(.renewalFailed) }
            throw error
        }
    }
    /// Scheduled renewal, as `CookiePlaybackTransport`'s: a ticket the server
    /// could not be asked for (a network handover, a server restart) is asked
    /// for again with backoff until it arrives or the current grant's cutoff
    /// ends playback. Any other failure has already failed closed in `renew`.
    private func renewBeforeCutoff(_ attempt: UUID) async {
        var tries = 0
        while true {
            do {
                try await renew(retryable: true)
                return
            } catch is PlaybackTicketUnavailable {
                let current = acquisition
                do { try await ContinuousClock().sleep(for: CookiePlaybackTransport.renewalRetryDelay(after: tries)) }
                catch { return }
                // Invalidation, a replacement, another renewal or the cutoff took over.
                guard generation == attempt, acquisition == current else { return }
                tries += 1
            } catch {
                return
            }
        }
    }
    private func arm(_ deadline: ContinuousClock.Instant, _ attempt: UUID) {
        renewal?.cancel(); cutoff?.cancel()
        cutoff = Task { @MainActor [weak self] in
            do { try await ContinuousClock().sleep(until: deadline) } catch { return }
            guard let self, self.generation == attempt else { return }
            self.invalidate(); self.onAuthorityLoss?(.expired)
        }
        let remaining = clock.now.duration(to: deadline)
        let renewAt = deadline.advanced(by: .zero - min(.seconds(30), remaining / 2))
        renewal = Task { @MainActor [weak self] in
            do { try await ContinuousClock().sleep(until: renewAt) } catch { return }
            guard let self, self.generation == attempt else { return }
            self.renewal = nil // Do not cancel the task that is performing renewal.
            await self.renewBeforeCutoff(attempt)
        }
    }
    public func invalidate() {
        generation = UUID()
        notifications.cancel()
        pending?.cancel(); pending = nil
        preflight?.cancel(); preflight = nil
        renewal?.cancel(); renewal = nil
        cutoff?.cancel(); cutoff = nil
        bytes?.invalidate(); bytes = nil
        lease = nil
        source = nil; endpoint = nil; mediaID = nil; authorization = nil
        engine.invalidate()
    }
}
#endif
