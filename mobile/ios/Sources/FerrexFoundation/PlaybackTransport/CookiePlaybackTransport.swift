#if canImport(AVFoundation) && canImport(CFNetwork)
import AVFoundation
import CFNetwork
import Foundation
import FerrexConnectFfi

extension FilmTrouble {
    /// AVPlayer names a decoder's trouble. Of a stream it says little that helps.
    init(_ error: (any Error)?) {
        guard let error = error as NSError? else { self = .unknown; return }
        let decoder: [AVError.Code] = [.decoderNotFound, .decodeFailed, .decoderTemporarilyUnavailable]
        if error.domain == NSURLErrorDomain { self = .network }
        else if error.domain == AVFoundationErrorDomain, decoder.contains(where: { $0.rawValue == error.code }) {
            self = error.userInfo[AVErrorMediaTypeKey] as? String == AVMediaType.audio.rawValue ? .audio : .video
        } else { self = .unknown }
    }

    /// What a film that has played makes of a ticket it does not get: another try. Nil where there is none to be had.
    init?(ticket error: any Error) {
        switch error {
        case PlaybackTransportError.ticketUnavailable: self = .network
        // The server is there, and has a trouble of its own.
        case PlaybackTransportError.ticketRefused(let status) where status >= 500:
            self = .refused(status: UInt16(clamping: status), mediaError: "internal")
        default: return nil
        }
    }

    /// The status with which the server itself refuses a stream. It also names its reason, which a proxy in the place of
    /// a server that is away does not.
    var refusal: Int? {
        guard case .refused(let status, let reason) = self, reason != nil || !(502...504).contains(status) else { return nil }
        return Int(status)
    }
}

extension AVPlayerItem {
    /// Everything that has come for this item, in bytes. Nil while AVPlayer does not say.
    var received: Int64? {
        let parts = (accessLog()?.events ?? []).map(\.numberOfBytesTransferred).filter { $0 >= 0 }
        return parts.isEmpty ? nil : parts.reduce(0, +)
    }

    /// Changes for as long as anything comes. A slow file grows by bytes long before it grows by seconds.
    struct Loaded: Equatable {
        let ranges: [CMTimeRange]
        let bytes: Int64?
    }
    var loaded: Loaded { Loaded(ranges: loadedTimeRanges.map(\.timeRangeValue), bytes: received) }
}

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
    /// What made AVPlayer give up last, and the access it had then. Not its error: that can name the address.
    var refusal: (trouble: FilmTrouble, lease: PlaybackCookieLease)? {
        failure ?? leased.flatMap { $0.item.status == .failed ? (FilmTrouble($0.item.error), $0.lease) : nil }
    }
    private var failure: (trouble: FilmTrouble, lease: PlaybackCookieLease)?
    /// Seconds of a film to begin with. AVPlayer alone waits for a whole piece of a stream, and for ever if that comes
    /// no faster than it plays.
    static let enough = 3.0
    /// The access of what plays now.
    var lease: PlaybackCookieLease? { leased?.lease }
    /// The transient zero clock during renewal is not a playback checkpoint.
    private(set) var replacingItem = false
    private var generation: UInt64 = 0
    /// Changes on every pause: a replacement resumes its captured playing rate
    /// only if no pause came while it was installing the new item.
    private var pauseIntent = UUID()
    private var itemStatus: NSKeyValueObservation?
    private let itemFailures = NativeNotificationSubscriptions()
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
    /// `stream` is what the server said to add to the address of the original for a stream made of it.
    public func replace(endpoint: NativeMediaEndpoint, stream: String? = nil, ticketSource: @escaping TicketSource) async throws {
        var url = try endpoint.resolve()
        if let stream {
            guard let address = URL(string: stream, relativeTo: url)?.absoluteURL else { throw PlaybackTransportError.invalidEndpoint }
            url = address
        }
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
        failure = nil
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
                observeStatus(of: leased.item)
                armDeadlines(deadline: started.advanced(by: .seconds(ticket.expiresIn)), item: leased.item, generation: expected)
                return
            }
            let asset = try lease.makeAsset()
            let previous = player.currentItem
            let position = player.currentTime()
            let rate = player.rate
            let resumable = pauseIntent
            let item = AVPlayerItem(asset: asset)
            item.preferredForwardBufferDuration = Self.enough
            replacingItem = true
            defer { if generation == expected { replacingItem = false } }
            player.pause()
            previous?.cancelPendingSeeks()
            previous?.asset.cancelLoading()
            itemStatus?.invalidate()
            player.replaceCurrentItem(with: item)
            leased = (lease, item)
            onItemInstalled?()
            observeStatus(of: item)
            armDeadlines(deadline: started.advanced(by: .seconds(ticket.expiresIn)), item: item, generation: expected)
            if previous != nil && position.isNumeric && position.seconds >= 0 {
                let sought = await begin(at: position)
                guard generation == expected, player.currentItem === item else { throw PlaybackTransportError.staleAuthority }
                // A false of an item that lives is the viewer's own jump, made meanwhile.
                if sought == nil || item.status == .failed {
                    giveUp(item.status == .failed ? FilmTrouble(item.error) : .network)
                    throw PlaybackTransportError.renewalFailed
                }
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
            case let missing as PlaybackTicketUnavailable: throw missing.atStart
            default: throw PlaybackTransportError.renewalFailed
            }
        }
    }

    /// Takes a new item to `position`, before it loads anything from its start. False when it failed or another one
    /// took its place, nil when AVPlayer is not there and nothing has come for `patience` seconds.
    ///
    /// A player that has played before sometimes makes the jump and never says so.
    func begin(at position: CMTime, patience: Int = 25) async -> Bool? {
        guard let item = player.currentItem else { return false }
        let jump = StartJump()
        player.seek(to: position, toleranceBefore: .zero, toleranceAfter: .zero) { finished in
            Task { @MainActor in jump.answer = finished }
        }
        // Counted, because the time an app is suspended does not count.
        let second = 100
        var waited = 0, there = 0, loaded = item.loaded
        while jump.answer == nil {
            guard player.currentItem === item, item.status != .failed else { return false }
            guard waited < patience * second else { return nil }
            do { try await Task.sleep(for: .milliseconds(10)) } catch { return nil }
            waited += 1
            if waited % second == 0, item.loaded != loaded {
                loaded = item.loaded
                waited = 0
            }
            let arrived = item.status == .readyToPlay && abs((player.currentTime() - position).seconds) < 0.1
            there = arrived ? there + 1 : 0
            if there == second / 4 { return true }
        }
        return jump.answer
    }

    /// Even while a renewal is on its way: what matters is the item, not the operation.
    private func observeStatus(of item: AVPlayerItem) {
        let current = ObjectIdentifier(item)
        itemStatus?.invalidate()
        itemStatus = item.observe(\.status, options: [.initial, .new]) { [weak self] observed, _ in
            // Transfer only what the error was about and which item it was
            // between KVO's callback executor and the main actor.
            let status = observed.status
            guard status == .failed || status == .readyToPlay else { return }
            let trouble = status == .failed ? FilmTrouble(observed.error) : nil
            Task { @MainActor [weak self] in
                guard let self, let item = self.leased?.item, ObjectIdentifier(item) == current else { return }
                if let trouble { self.giveUp(trouble) }
                else if item.status == .readyToPlay { self.onItemReady?() }
            }
        }
        // An item that breaks in the middle stays "ready".
        itemFailures.cancel()
        itemFailures.append(NotificationCenter.default.addObserver(forName: AVPlayerItem.failedToPlayToEndTimeNotification,
                                                                   object: item, queue: .main) { [weak self] notification in
            let trouble = FilmTrouble(notification.userInfo?[AVPlayerItemFailedToPlayToEndTimeErrorKey] as? NSError)
            MainActor.assumeIsolated {
                guard let self, let item = self.leased?.item, ObjectIdentifier(item) == current else { return }
                self.giveUp(trouble)
            }
        })
        itemFailures.append(NotificationCenter.default.addObserver(forName: AVPlayerItem.playbackStalledNotification,
                                                                   object: item, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let item = self?.leased?.item, ObjectIdentifier(item) == current else { return }
                // More than to begin with, so that the next pause is not soon.
                item.preferredForwardBufferDuration = 8
            }
        })
    }

    /// The current item will not go on by itself.
    private func giveUp(_ trouble: FilmTrouble) {
        failure = leased.map { (trouble, $0.lease) }
        invalidate()
        onAuthorityLoss?(.streamFailed)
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
        itemFailures.cancel()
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

/// What AVPlayer says of a jump.
@MainActor
private final class StartJump {
    var answer: Bool?
}

#endif
