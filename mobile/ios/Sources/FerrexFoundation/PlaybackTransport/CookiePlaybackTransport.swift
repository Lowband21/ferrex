#if canImport(AVFoundation) && canImport(CFNetwork)
import AVFoundation
import CFNetwork
import Foundation

extension PlaybackCookieLease {
    /// Construct with supported AVFoundation options only. No shared cookie jar
    /// writes, account headers, tokenized playlist URLs or external playback.
    @MainActor
    func makeAsset() throws -> AVURLAsset {
        guard Date() < expiresAt else { throw PlaybackTransportError.expired }
        if direct && !Self.systemProxyIsDisabled() {
            throw PlaybackTransportError.proxyIsolationUnavailable
        }
        let restrictions: AVAssetReferenceRestrictions = [
            .forbidCrossSiteReference, .forbidRemoteReferenceToLocal,
            .forbidLocalReferenceToRemote, .forbidLocalReferenceToLocal
        ]
        return AVURLAsset(url: url, options: [
            AVURLAssetHTTPCookiesKey: [cookie],
            AVURLAssetReferenceRestrictionsKey: restrictions.rawValue
        ])
    }

    // AVURLAsset has no documented per-asset proxy override. Fail closed for a
    // configured proxy/PAC rather than sending a secret loopback URL to it. The
    // connectivity owner must invalidate playback on network/proxy changes and
    // resume only with fresh authority. Physical acceptance must test this path.
    static func systemProxyConfiguration() -> NSDictionary? {
        guard let settings = CFNetworkCopySystemProxySettings()?.takeRetainedValue() as? [String: Any] else { return nil }
        return settings as NSDictionary
    }
    static func systemProxyIsDisabled() -> Bool {
        guard let settings = systemProxyConfiguration() as? [String: Any] else { return false }
        return !containsEnabledProxy(settings)
    }


}

/// Native media effect adapter, not the account/session state machine. The
/// identity owner supplies a current authenticated ticket source and must call
/// invalidate BEFORE logout, account/server switch, loss of content access or
/// a route replacement. A network path change is not one: the route keeps its
/// address, and a renewal that goes unanswered is retried until the cutoff.
/// Reconnect uses replace with the new bridge URL; never reuse an old loopback
/// capability.
///
/// Renewal keeps the playing item. The server renews a live grant in place:
/// the ticket carries the same credential with a new window, so the asset's
/// cookie stays valid and only the local cutoff and next renewal move. Only a
/// new grant (the old one lapsed or was revoked, or the login rotated) needs a
/// new asset, and then the item is replaced at the observed position.
@MainActor
public final class CookiePlaybackTransport {
    public typealias TicketSource = @MainActor () async throws -> PlaybackCookieTicket
    public let player: AVPlayer
    public var onAuthorityLoss: (@MainActor (PlaybackTransportError) -> Void)?
    var onItemInstalled: (@MainActor () -> Void)?
    var onItemReady: (@MainActor () -> Void)?
    /// The transient zero clock during renewal is not a playback checkpoint.
    private(set) var replacingItem = false
    private var generation: UInt64 = 0
    /// Changes on every pause: a replacement resumes its captured playing rate
    /// only if no pause came while it was installing the new item.
    private var pauseIntent = UUID()
    private var itemStatus: NSKeyValueObservation?
    private var source: TicketSource?
    private var endpoint: URL?
    private var mediaID: UUID?
    /// The lease whose cookie the current item's asset sends, and that item.
    private var leased: (lease: PlaybackCookieLease, item: AVPlayerItem)?
    private var ticketTask: Task<PlaybackCookieTicket, Error>?
    private var renewal: Task<Void, Never>?
    private var cutoff: Task<Void, Never>?
    private let clock = ContinuousClock()

    public init(player: AVPlayer) {
        self.player = player
        // The loopback capability is local to this process/device. Sending it to
        // an AirPlay receiver is not an authorized transport handoff.
        player.allowsExternalPlayback = false
        #if os(iOS)
        // Keep the audio going when the app leaves the foreground with a video
        // layer attached (background audio), as Android's playback service does.
        player.audiovisualBackgroundPlaybackPolicy = .continuesIfPossible
        #endif
    }

    #if os(iOS)
    /// Only the common owner supplies this capability. Both sides of acquisition
    /// check the native lifetime, in addition to this transport's operation fence.
    public func replace(endpoint: NativeMediaEndpoint, ticketSource: @escaping TicketSource) async throws {
        let url = try endpoint.resolve()
        try await replace(url: url, mediaID: endpoint.mediaID) {
            _ = try endpoint.resolve()
            let ticket = try await ticketSource()
            _ = try endpoint.resolve()
            return ticket
        }
        _ = try endpoint.resolve()
    }
    #endif

    /// Internal preparation and cookie-scope test seam. Product callers use the
    /// authority-fenced endpoint; the common owner decides when to call play().
    func replace(url: URL, mediaID: UUID, ticketSource: @escaping TicketSource) async throws {
        invalidate()
        endpoint = url
        self.mediaID = mediaID
        source = ticketSource
        try await renew()
    }

    /// Fetch a fresh ticket now. A renewed grant keeps the current item; a new
    /// grant replaces it. Also call after the identity owner rotates a login
    /// token: a bound server credential fails closed on parent rotation, so the
    /// new login's ticket is a new grant. It is not a refresh token.
    public func renew() async throws { try await renew(retryable: false) }

    /// `retryable`: a `PlaybackTicketUnavailable` from the ticket source is
    /// rethrown without ending playback, for the scheduled renewal to retry.
    private func renew(retryable: Bool) async throws {
        guard let source, let endpoint, let mediaID else { throw PlaybackTransportError.staleAuthority }
        generation &+= 1
        let expected = generation
        renewal?.cancel()
        renewal = nil
        ticketTask?.cancel()
        // Keep the old hard cutoff armed while ticket acquisition is pending.
        let started = clock.now
        let wallStarted = Date()
        do {
            let pending = Task { @MainActor in try await source() }
            ticketTask = pending
            let ticket = try await withTaskCancellationHandler {
                try await pending.value
            } onCancel: {
                pending.cancel()
            }
            try Task.checkCancellation()
            guard generation == expected else { throw PlaybackTransportError.staleAuthority }
            ticketTask = nil
            let lease = try PlaybackCookieLease(ticket: ticket, mediaID: mediaID, url: endpoint,
                                                requestStartedAt: wallStarted, elapsed: started.duration(to: clock.now))
            if let leased, !replacingItem, player.currentItem === leased.item, leased.item.status != .failed,
               lease.renews(leased.lease) {
                // Renewed in place: the asset already sends this credential.
                // Nothing touches the item, its position, rate or tracks. An
                // overlapping replacement still in progress is completed by
                // the replacement path instead, which also clears its flag.
                self.leased = (lease, leased.item)
                observeStatus(of: leased.item, generation: expected)
                armDeadlines(deadline: started.advanced(by: .seconds(ticket.expiresIn)), item: leased.item, generation: expected)
                return
            }
            let asset = try lease.makeAsset()
            let previous = player.currentItem
            let position = player.currentTime()
            let rate = player.rate
            let resumable = pauseIntent
            let item = AVPlayerItem(asset: asset)
            replacingItem = true
            defer { if generation == expected { replacingItem = false } }
            player.pause()
            previous?.cancelPendingSeeks()
            previous?.asset.cancelLoading()
            itemStatus?.invalidate()
            player.replaceCurrentItem(with: item)
            leased = (lease, item)
            onItemInstalled?()
            observeStatus(of: item, generation: expected)
            armDeadlines(deadline: started.advanced(by: .seconds(ticket.expiresIn)), item: item, generation: expected)
            if previous != nil && position.isNumeric && position.seconds >= 0 {
                let sought = await player.seek(to: position, toleranceBefore: .zero, toleranceAfter: .zero)
                guard generation == expected, player.currentItem === item else { throw PlaybackTransportError.staleAuthority }
                guard sought else { throw PlaybackTransportError.renewalFailed }
            }
            // A pause while the new item was seeking wins over the old item's rate.
            if rate > 0, pauseIntent == resumable { player.playImmediately(atRate: rate) }
        } catch {
            if retryable, error is PlaybackTicketUnavailable, generation == expected {
                // Nothing was installed and the current grant's cutoff stays armed.
                throw error
            }
            if generation == expected {
                invalidate()
                onAuthorityLoss?(.renewalFailed)
            }
            // Do not propagate URLSession/AVPlayer errors that can contain secret
            // URLs, cookies or Authorization values into the host's logging path.
            // A ticket refusal's status and an unanswered ticket carry neither.
            switch error {
            case PlaybackTransportError.ticketRefused(let status): throw PlaybackTransportError.ticketRefused(status: status)
            case is PlaybackTicketUnavailable: throw PlaybackTransportError.ticketUnavailable
            default: throw PlaybackTransportError.renewalFailed
            }
        }
    }

    private func observeStatus(of item: AVPlayerItem, generation expected: UInt64) {
        itemStatus?.invalidate()
        itemStatus = item.observe(\.status, options: [.initial, .new]) { [weak self] observed, _ in
            // Transfer only a Boolean and the operation fence between KVO's
            // callback executor and the main actor, never a raw AV error.
            let status = observed.status
            guard status == .failed || status == .readyToPlay else { return }
            let ready = status == .readyToPlay
            Task { @MainActor [weak self] in
                guard let self, self.generation == expected else { return }
                if ready {
                    guard self.player.currentItem?.status == .readyToPlay else { return }
                    self.onItemReady?()
                    return
                }
                self.invalidate()
                self.onAuthorityLoss?(.streamFailed)
            }
        }
    }

    private func armDeadlines(deadline: ContinuousClock.Instant, item: AVPlayerItem, generation expected: UInt64) {
        cutoff?.cancel()
        let remaining = clock.now.duration(to: deadline)
        let renewAt = deadline.advanced(by: .zero - min(.seconds(30), remaining / 2))
        let player = self.player
        cutoff = Task { @MainActor [weak self] in
            do { try await ContinuousClock().sleep(until: deadline) } catch { return }
            guard player.currentItem === item else { return }
            // This old lease's cutoff stays active while renewal is pending,
            // even though the operation generation changes. It also stops the
            // player if the owner releases this adapter without invalidating it.
            if let self {
                self.invalidate()
                self.onAuthorityLoss?(.expired)
            } else {
                player.pause()
                item.cancelPendingSeeks()
                item.asset.cancelLoading()
                player.replaceCurrentItem(with: nil)
            }
        }
        renewal = Task { @MainActor [weak self] in
            do { try await ContinuousClock().sleep(until: renewAt) } catch { return }
            guard let self, self.generation == expected else { return }
            self.renewal = nil // Do not cancel the task that is performing renewal.
            await self.renewBeforeCutoff()
        }
    }

    /// Scheduled renewal. A ticket the server could not be asked for (a Wi-Fi
    /// to cellular handover, a route being redialed) is asked for again with
    /// backoff until it arrives or the current grant's cutoff ends playback.
    /// Any other failure has already failed closed in `renew`.
    private func renewBeforeCutoff() async {
        var attempt = 0
        while true {
            do {
                try await renew(retryable: true)
                return
            } catch is PlaybackTicketUnavailable {
                let current = generation
                do { try await ContinuousClock().sleep(for: Self.renewalRetryDelay(after: attempt)) } catch { return }
                // Invalidation, replacement, another renewal or the cutoff took over.
                guard generation == current else { return }
                attempt += 1
            } catch {
                return
            }
        }
    }

    /// 2, 4, 8, then every 15 seconds.
    static func renewalRetryDelay(after attempt: Int) -> Duration {
        .seconds(min(15, 2 << min(attempt, 3)))
    }

    /// Pause the current item. Use this, not `player.pause()`, for a user or
    /// system pause: a replacement in progress then stays paused too.
    public func pause() {
        pauseIntent = UUID()
        player.pause()
    }

    public func invalidate() {
        generation &+= 1
        replacingItem = false
        renewal?.cancel()
        cutoff?.cancel()
        ticketTask?.cancel()
        ticketTask = nil
        itemStatus?.invalidate()
        itemStatus = nil
        renewal = nil
        cutoff = nil
        source = nil
        endpoint = nil
        mediaID = nil
        leased = nil
        player.pause()
        player.currentItem?.cancelPendingSeeks()
        player.currentItem?.asset.cancelLoading()
        player.replaceCurrentItem(with: nil)
    }
}

#endif
