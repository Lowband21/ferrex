#if os(iOS)
import Foundation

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
        engine.onFailure = { [weak self] _ in
            self?.invalidate()
            self?.onAuthorityLoss?(.renewalFailed)
        }
    }
    /// Production admission accepts only the shared owner's retained capability.
    public func replace(endpoint: NativeMediaEndpoint, container: LocalPlaybackEngine.Container? = nil,
                        ticketSource: @escaping TicketSource) async throws {
        let lifetime = endpoint.lifetime
        let url = try endpoint.resolve()
        let completed = try await replace(url: url, mediaID: endpoint.mediaID, container: container,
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
    private func replace(url: URL, mediaID: UUID, container: LocalPlaybackEngine.Container?,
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
            let actualContainer: LocalMediaContainer
            if let container { actualContainer = container }
            else {
                let task = Task.detached { try LocalMediaContainer.detect(bytes.read(offset: 0, count: 4096)) }
                preflight = task
                actualContainer = try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
                guard generation == attempt, authorization() else { throw PlaybackTransportError.staleAuthority }
                preflight = nil
            }
            try await engine.prepare(source: bytes, container: actualContainer, validFor: clock.now.duration(to: deadline), authorization: authorization)
            guard generation == attempt, authorization() else { throw PlaybackTransportError.staleAuthority }
            arm(deadline, attempt)
            return attempt
        } catch {
            if generation == attempt { invalidate(); onAuthorityLoss?(.renewalFailed) }
            throw error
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
    public func renew() async throws {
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
            try engine.renew(validFor: clock.now.duration(to: deadline))
            arm(deadline, attempt)
        } catch {
            if generation == attempt, acquisition == requestID { invalidate(); onAuthorityLoss?(.renewalFailed) }
            throw error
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
            self.renewal = nil
            try? await self.renew()
        }
    }
    public func invalidate() {
        generation = UUID()
        pending?.cancel(); pending = nil
        preflight?.cancel(); preflight = nil
        renewal?.cancel(); renewal = nil
        cutoff?.cancel(); cutoff = nil
        bytes?.invalidate(); bytes = nil
        source = nil; endpoint = nil; mediaID = nil; authorization = nil
        engine.invalidate()
    }
}
#endif
