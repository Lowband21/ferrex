import AVFoundation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationFfi
import Observation
import SwiftUI

/// A position always belongs to the opened edition. A failed send keeps the
/// original operation ID until the server answers that exact write.
@MainActor @Observable
final class CatalogWriter {
    private let connection: CatalogConnection
    private let plan: CatalogPlanHandle
    private let journal: CatalogProgressHandle
    private(set) var saving = false
    private(set) var uncertain = false
    private(set) var retired = false

    init(connection: CatalogConnection, plan: CatalogPlanHandle, playback: CatalogPlayback) {
        self.connection = connection
        self.plan = plan
        journal = CatalogProgressHandle(revision: playback.revision, durationMs: playback.durationMs,
                                        resumeMs: playback.resumeMs)
    }

    func retire() { retired = true }

    func observe(_ milliseconds: UInt64) {
        if !retired { journal.observe(sourceMs: milliseconds) }
    }

    func save(flush: Bool, retry: Bool = false) async throws -> Bool {
        guard !retired, !saving else { return false }
        try connection.data.requireCurrent(connection.session)
        let checkpoint = retry ? journal.retry() : journal.prepare(operationId: UUID().uuidString.lowercased(),
            monoUs: HostClock.sample().continuousUS, flush: flush)
        guard let checkpoint else { return !uncertain && (!flush || !journal.unsettled()) }
        saving = true
        defer { saving = false }
        do {
            let request = try plan.saveTime(current: connection.grant, operationId: checkpoint.operationId,
                                            expectedRevision: checkpoint.expectedRevision, sourceMs: checkpoint.sourceMs)
            let answer = try await connection.send(request)
            guard !retired, case .receipt(let receipt) = answer.value,
                  journal.acknowledge(operationId: receipt.operationId, revision: receipt.revision) else {
                throw NativeRequestError.stale
            }
            uncertain = false
            return true
        } catch {
            journal.failed(operationId: checkpoint.operationId)
            uncertain = true
            switch error {
            case NativeRequestError.http(let status) where [401, 403, 404, 409, 410].contains(status): throw error
            case NativeRequestError.stale, NativeRequestError.notReady, is CancellationError: throw error
            default: return false
            }
        }
    }
}

@MainActor @Observable
final class CatalogPlayer {
    let engine = AVPlayer()
    let playback: CatalogPlayback
    let writer: CatalogWriter
    private let loader: CatalogResourceLoader
    private let plan: CatalogPlanHandle
    private let connection: CatalogConnection
    private let verifiedAt: UInt64
    private let replay: Bool
    @ObservationIgnored private var media: NativeMediaSession?
    @ObservationIgnored private var check: Task<Void, Never>?
    @ObservationIgnored private var save: Task<Void, Never>?
    @ObservationIgnored private var seeking: Task<Void, Never>?
    @ObservationIgnored private var onRevoke: (@MainActor () -> Void)?
    private(set) var ready = false
    private(set) var playing = false
    private(set) var seconds = 0.0
    private(set) var duration = 0.0
    private(set) var errorMessage: String?
    private(set) var stopped = false
    private(set) var leaving = false
    private var started = false
    private var foreground = true
    private var wantsPlay = true
    private var rendered = false
    private var needsFlush = false
    private var deadline: UInt64 = 0

    init(connection: CatalogConnection, plan: CatalogPlanHandle, playback: CatalogPlayback, probe: CatalogChunk,
         verifiedAt: UInt64, replay: Bool) throws {
        self.connection = connection
        self.plan = plan
        self.playback = playback
        self.verifiedAt = verifiedAt
        self.replay = replay
        loader = try CatalogResourceLoader(connection: connection, plan: plan, part: playback.part, probe: probe)
        writer = CatalogWriter(connection: connection, plan: plan, playback: playback)
        engine.allowsExternalPlayback = false
    }

    func stop() {
        guard !stopped else { return }
        stopped = true
        check?.cancel()
        seeking?.cancel()
        save?.cancel()
        onRevoke = nil
        if let media {
            media.beforeRevoke = nil
            connection.mediaOwner?.endCatalogMedia(media)
        }
        media = nil
        writer.retire()
        engine.pause()
        engine.replaceCurrentItem(with: nil)
        loader.retire()
    }

    private func invalidate() {
        if stopped { return }
        let callback = onRevoke
        stop()
        callback?()
    }

    private var current: Bool {
        !stopped && connection.data.featureSession == connection.session &&
            connection.data.repository.bound == connection.session.scope && deadline > HostClock.sample().continuousUS
    }

    /// The owner's verified deadline, the server's lease expiry and the live
    /// probe all limit how long buffered playback can remain on this device.
    private func authorize(_ media: NativeMediaSession, since start: UInt64) throws {
        try connection.data.requireCurrent(connection.session)
        guard !stopped, let owner = connection.mediaOwner, let identity = connection.data.verifiedIdentity else {
            throw NativeRequestError.stale
        }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let lease = try plan.resource(current: connection.grant, part: playback.part, nowMs: nowMs)
        deadline = start + UInt64(min(7_000, max(0, lease.expiresMs - nowMs))) * 1_000
        guard deadline > HostClock.sample().continuousUS else { throw NativeRequestError.stale }
        try owner.bindCatalogMedia(media, for: identity, until: deadline, video: playback.video)
    }

    func run(_ revoke: @escaping @MainActor () -> Void) async {
        guard !started, !stopped else { return }
        started = true
        onRevoke = revoke
        let media = NativeMediaSession(player: engine, command: { [weak self] command in
            guard let self, self.current else { return }
            switch command {
            case .play: self.play()
            case .pause: self.pause()
            case .seek(let seconds): self.seek(seconds)
            }
        }, observation: { _ in })
        self.media = media
        do { try authorize(media, since: verifiedAt) }
        catch { invalidate(); return }
        media.beforeRevoke = { [weak self] in
            Task { @MainActor in self?.invalidate() }
        }
        let item = AVPlayerItem(asset: loader.asset)
        item.preferredForwardBufferDuration = 3
        engine.replaceCurrentItem(with: item)
        check = Task { @MainActor [weak self, weak media] in
            do {
                while !Task.isCancelled {
                    try await Task.sleep(for: .seconds(2))
                    guard let self, let media, self.current else { return }
                    let start = HostClock.sample().continuousUS
                    try await self.loader.check()
                    guard self.current else { self.invalidate(); return }
                    try self.authorize(media, since: start)
                }
            } catch { if !Task.isCancelled { self?.invalidate() } }
        }
        while !Task.isCancelled && !stopped {
            guard current else { invalidate(); return }
            if item.status == .failed || engine.status == .failed {
                errorMessage = "This device could not play the source. Check the format and server connection."
                engine.pause()
                ready = false
            } else if item.status == .readyToPlay {
                if !ready {
                    if !playback.video {
                        // Listening plans exclude alternate picture tracks and
                        // attached images even in a mixed container.
                        for track in item.tracks where track.assetTrack?.mediaType == .video {
                            track.isEnabled = false
                        }
                    }
                    let total = item.duration.seconds
                    if total.isFinite && total > 0 { duration = total }
                    ready = true
                    if !replay, let resume = playback.resumeMs, resume > 0 {
                        seek(Double(resume) / 1_000)
                    } else if wantsPlay { play() }
                }
                let wasPlaying = playing
                playing = engine.timeControlStatus == .playing
                if playing { rendered = true }
                if wasPlaying && !playing { needsFlush = true }
                sample()
                if rendered && !playing && duration > 0 && seconds >= duration {
                    writer.observe(0)
                    wantsPlay = false
                }
                if !writer.saving && !writer.uncertain && !leaving && save == nil {
                    let flush = needsFlush
                    needsFlush = false
                    save = Task { @MainActor [weak self] in
                        guard let self else { return }
                        defer { self.save = nil }
                        do {
                            if try await self.writer.save(flush: flush) == false { self.pause() }
                        } catch { if !Task.isCancelled { self.invalidate() } }
                    }
                }
            }
            do { try await Task.sleep(for: .milliseconds(250)) } catch { break }
        }
        stop()
    }

    private func sample() {
        guard current, ready, seeking == nil, engine.currentItem?.status == .readyToPlay else { return }
        let measured = engine.currentTime().seconds
        guard measured.isFinite, measured >= 0, measured < Double(Int64.max) / 1000 else { return }
        seconds = measured
        // Ready and the initial seek can both precede audio admission. A
        // rejected start must leave the previous position intact on exit.
        guard rendered else { return }
        writer.observe(duration > 0 && measured >= duration ? 0 : UInt64(measured * 1000))
    }

    func sceneActive(_ value: Bool) {
        foreground = value
        if !value { pause() }
    }

    func play() {
        guard current, ready, foreground, !writer.uncertain, !leaving, let media else { return }
        wantsPlay = true
        if duration > 0 && seconds >= duration { seek(0); return }
        guard connection.mediaOwner?.activateCatalogAudio(media) == true else {
            errorMessage = "Audio output unavailable. Check the device and try Play again."
            return
        }
        errorMessage = nil
        engine.play()
    }

    func pause() {
        wantsPlay = false
        engine.pause()
        guard ready else { return }
        sample()
        needsFlush = true
    }

    func seek(_ value: Double) {
        guard current, ready, !leaving, !writer.uncertain, value.isFinite,
              value >= 0, value < Double(Int64.max) / 1_000 else { return }
        let target = duration > 0 ? min(max(0, duration - 0.05), value) : value
        engine.pause()
        seeking?.cancel()
        seeking = Task { @MainActor [weak self] in
            guard let self else { return }
            let time = CMTime(seconds: target, preferredTimescale: 1000)
            let complete = await self.engine.seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero)
            guard !Task.isCancelled, self.current else { return }
            self.seeking = nil
            if complete {
                self.sample()
                self.needsFlush = true
                if self.wantsPlay { self.play() }
            } else { self.errorMessage = "The player could not seek to this position." }
        }
    }

    func finish() async -> Bool {
        guard !leaving, current else { return false }
        leaving = true
        defer { leaving = false }
        pause()
        await seeking?.value
        await save?.value
        guard current else { return false }
        sample()
        do {
            if writer.uncertain {
                guard try await writer.save(flush: true, retry: true) else { return false }
            }
            return try await writer.save(flush: true)
        } catch {
            invalidate()
            return false
        }
    }
}
