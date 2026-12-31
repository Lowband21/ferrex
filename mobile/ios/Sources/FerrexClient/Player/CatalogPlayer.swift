import AVFoundation
import struct FerrexRemoteCoreFfi.PartyTarget
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi
import Observation
import SwiftUI

/// A position always belongs to the opened edition. A failed send keeps the
/// original operation ID until the server answers that exact write.
@MainActor @Observable
final class CatalogWriter {
    private let connection: CatalogConnection?
    private let saved: SavedSource?
    private let plan: CatalogPlanHandle?
    private var lastSavedAt: UInt64 = 0
    private var settled = false
    private let journal: CatalogProgressHandle
    private(set) var saving = false
    private(set) var uncertain = false
    private(set) var retired = false

    init(connection: CatalogConnection, plan: CatalogPlanHandle, playback: CatalogPlayback) {
        self.connection = connection
        saved = nil
        self.plan = plan
        journal = CatalogProgressHandle(revision: playback.revision, durationMs: playback.durationMs,
                                        resumeMs: playback.resumeMs)
    }

    init(saved: SavedSource) {
        self.saved = saved
        connection = nil
        plan = nil
        let playback = saved.item.playback
        journal = CatalogProgressHandle(revision: playback.revision, durationMs: playback.durationMs,
                                        resumeMs: playback.resumeMs)
    }

    func retire() { retired = true }

    func finished() { if !retired { journal.finish() } }
    func discontinuity() { if !retired { journal.discontinuity() } }

    func observe(_ milliseconds: UInt64) {
        if !retired { journal.rendered(sourceMs: milliseconds, monoUs: HostClock.sample().continuousUS) }
    }

    func save(flush: Bool, retry: Bool = false, settle: Bool = false) async throws -> Bool {
        guard !retired, !saving else { return false }
        if let saved {
            let now = HostClock.sample().continuousUS
            if settled || (!flush && now < lastSavedAt + 5_000_000) { return true }
            guard saved.current else { throw NativeRequestError.stale }
            guard let sample = journal.localSample(), settle || !sample.finished else { return true }
            saving = true
            defer { saving = false }
            do {
                try await saved.record(source: sample.sourceMs, played: sample.playedMs,
                                       finished: sample.finished, settle: settle)
                settled = settle
                lastSavedAt = now
                uncertain = false
                return true
            } catch {
                uncertain = true
                return false
            }
        }
        guard let connection, let plan else { throw NativeRequestError.stale }
        try connection.data.requireCurrent(connection.session)
        let checkpoint = retry ? journal.retry() : journal.prepare(operationId: UUID().uuidString.lowercased(),
            monoUs: HostClock.sample().continuousUS, flush: flush)
        guard let checkpoint else { return !uncertain && (!flush || !journal.unsettled()) }
        saving = true
        defer { saving = false }
        do {
            let request = try plan.checkpoint(current: connection.grant, operationId: checkpoint.operationId,
                                            expectedRevision: checkpoint.expectedRevision, sourceMs: checkpoint.sourceMs, finished: checkpoint.finished, playedMs: checkpoint.playedMs)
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
    /// A probe of the next recording never reserves a queue occurrence. The
    /// browser validates and moves its cursor only when the engine changes item.
    @MainActor
    struct PreparedRecording {
        let plan: CatalogPlanHandle
        let playback: CatalogPlayback
        let probe: CatalogChunk
        let verifiedAt: UInt64
        let title: String
        let artist: String?
        let trim: Float
        let commit: @MainActor () -> Bool
    }

    let engine = AVQueuePlayer(items: [])
    private(set) var playback: CatalogPlayback
    private(set) var writer: CatalogWriter
    private var previous: CatalogWriter?
    var uncertain: Bool { writer.uncertain || previous?.uncertain == true }
    private var loader: CatalogResourceLoader
    let videoDecoder: LocalPlaybackEngine?
    @ObservationIgnored var playingOrder: CatalogLineupHandle?
    @ObservationIgnored weak var queueParty: WatchParty?
    @ObservationIgnored var playAcrossDevices: (@MainActor () -> Bool)?
    var deviceStation: String? {
        guard partyReady, rendered, let connection, let plan, let playingOrder else { return nil }
        return playingOrder.deviceStation(current: connection.grant, plan: plan)
    }
    @ObservationIgnored var sleepDue: (@MainActor () -> Bool)?
    @ObservationIgnored private var publishing: Task<Void, Never>?
    @ObservationIgnored private var lastQueueCheck: UInt64 = 0
    private(set) var plan: CatalogPlanHandle?
    @ObservationIgnored private var activeItem: AVPlayerItem?
    @ObservationIgnored private var nextItem: (PreparedRecording, CatalogResourceLoader, AVPlayerItem)?
    @ObservationIgnored private var preparing: Task<Void, Never>?
    @ObservationIgnored private var upcoming: (@MainActor () async throws -> PreparedRecording?)?
    @ObservationIgnored private var attempted = false
    @ObservationIgnored private var itemNumber = 0
    // Two consecutive entries can use the same file. Bind the visible
    // clock, lyric cursor and output tap to the installed occurrence.
    private(set) var playbackInstance = UUID()
    private let connection: CatalogConnection?
    private let saved: SavedSource?
    private let verifiedAt: UInt64
    private let replay: Bool
    private let startMs: UInt64?
    private(set) var ended = false
    @ObservationIgnored private var endObservation: Task<Void, Never>?
    @ObservationIgnored private var media: NativeMediaSession?
    @ObservationIgnored private var check: Task<Void, Never>?
    @ObservationIgnored private var save: Task<Void, Never>?
    @ObservationIgnored private var seeking: Task<Void, Never>?
    @ObservationIgnored private var onRevoke: (@MainActor () -> Void)?
    @ObservationIgnored private let tracks = AVPlaybackTrackAdapter()
    private let dialogue: String?
    private let files: [CatalogTextFile]
    @ObservationIgnored private var nativeText: [String: String] = [:]
    @ObservationIgnored private var loadingText: Task<Void, Never>?
    @ObservationIgnored private var textChoice = 0
    private(set) var audioTracks: [NativePlaybackTrack] = []
    private(set) var subtitles: [NativePlaybackTrack] = []
    private(set) var permitsOff = false
    private(set) var languageNotice: String?
    private(set) var ready = false
    private(set) var playing = false
    private(set) var seconds = 0.0
    private(set) var duration = 0.0
    private(set) var errorMessage: String?
    private(set) var stopped = false
    private(set) var leaving = false
    private var started = false
    private var foreground = true
    private var listeningTitle: String?
    private(set) var listeningArtist: String?
    private(set) var cover: UIImage?
    @ObservationIgnored var artwork: (@MainActor () async -> Data?)?
    @ObservationIgnored private var painting: Task<Void, Never>?

    private func updateCover() {
        painting?.cancel()
        cover = nil
        guard let artwork, listening, current else { return }
        let generation = itemNumber
        painting = Task { @MainActor [weak self] in
            guard let bytes = await artwork(), !Task.isCancelled, let self, self.current,
                  generation == self.itemNumber, !self.leaving, let image = UIImage(data: bytes) else { return }
            self.cover = image
            self.media?.setListeningArt(image)
        }
    }
    var listening: Bool { listeningTitle != nil }
    @ObservationIgnored private var changeTrack: (@MainActor (Bool) -> Void)?
    @ObservationIgnored private var completion: (@MainActor () -> Void)?
    @ObservationIgnored private var listeningTask: Task<Void, Never>?
    private var wantsPlay = true
    @ObservationIgnored private(set) weak var watchParty: WatchParty?
    @ObservationIgnored private var exitVideo: (@MainActor () async -> Void)?
    @ObservationIgnored private(set) var partyRate: Float = 1
    @ObservationIgnored private var initialVolume: Float = 1

    var partyTarget: PartyTarget? {
        guard !stopped, let connection, let plan, playback.video || plan.playlistGroup(),
              let target = try? plan.partySelection(current: connection.grant) else { return nil }
        return PartyTarget(item: target.item, file: target.file, episode: target.episode)
    }

    func registerVideo(_ party: WatchParty, guest: Bool, exit: @escaping @MainActor () async -> Void) {
        guard partyTarget != nil else { return }
        watchParty = party
        initialVolume = engine.volume
        exitVideo = exit
        if guest { wantsPlay = false }
        party.catalog = self
    }

    var partyReady: Bool { current && (foreground || listening) && ready && !uncertain && !leaving && !ended && seeking == nil }

    @ObservationIgnored private var closingParty: Task<Bool, Never>?

    /// A new occurrence can arrive during the last renderer receipt.
    /// Join the existing flush so a late EOF cannot close the new screen.
    func closePartyVideo() async -> Bool {
        if let closingParty { return await closingParty.value }
        guard let exitVideo else { return false }
        let close = Task { @MainActor [weak self] in
            guard let self, await self.finish() else { return false }
            await exitVideo()
            return true
        }
        closingParty = close
        defer { closingParty = nil }
        return await close.value
    }

    func setPartyRate(_ rate: Float) {
        guard rate.isFinite, rate > 0 else { return }
        partyRate = min(2, max(0.5, rate))
        if let videoDecoder { videoDecoder.setRate(partyRate) }
        else if engine.rate > 0 { engine.rate = partyRate }
    }

    func setPartyGain(_ gain: Float) {
        let value = min(1, max(0, gain))
        if let videoDecoder { videoDecoder.setGain(value) } else { engine.volume = initialVolume * value }
    }

    @ObservationIgnored weak var channelSession: ChannelPlayerSession?
    var programmePosition: NativeChannelPosition? {
        guard let session = channelSession, let id = session.launch, session.acceptsLibrary(id),
              rendered, seconds.isFinite, seconds >= 0, seconds < Double(Int64.max) / 1000 else { return nil }
        let length: UInt64? = duration.isFinite && duration > 0 && duration < Double(Int64.max) / 1000 ? UInt64(duration * 1000) : nil
        let elapsed = UInt64(seconds * 1000)
        return NativeChannelPosition(id: id, positionMS: min(elapsed, length ?? .max), durationMS: length, ended: ended)
    }

    func toggleHere() {
        if let session = channelSession {
            if playing { pause(); session.paused(programmePosition) } else { session.resume() }
            return
        }
        if let watchParty, watchParty.controlling { watchParty.toggle() }
        else if playing { pause() } else { play() }
    }

    func seekHere(_ seconds: Double) {
        if let watchParty, watchParty.controlling { watchParty.seek(to: seconds) }
        else { seek(seconds) }
    }

    func skipHere(_ delta: Double) {
        if let watchParty, watchParty.controlling { watchParty.skip(by: delta) }
        else { seek(max(0, seconds + delta)) }
    }
    private var rendered = false
    private var needsFlush = false
    private var deadline: UInt64 = 0

    init(connection: CatalogConnection, plan: CatalogPlanHandle, playback: CatalogPlayback, probe: CatalogChunk,
         verifiedAt: UInt64, replay: Bool, startMs: UInt64? = nil, trim: Float = 1, dialogue: String? = nil,
         files: [CatalogTextFile] = []) throws {
        self.connection = connection
        saved = nil
        self.plan = plan
        self.playback = playback
        self.verifiedAt = verifiedAt
        self.replay = replay
        self.startMs = startMs
        self.dialogue = dialogue
        self.files = files
        let resource = try CatalogResourceLoader(connection: connection, plan: plan, part: playback.part, probe: probe)
        loader = resource
        videoDecoder = playback.video && (resource.requiresLocalVideo || playback.clipStartMs != nil || !files.isEmpty) ? LocalPlaybackEngine() : nil
        writer = CatalogWriter(connection: connection, plan: plan, playback: playback)
        engine.allowsExternalPlayback = false
        engine.volume = trim
        engine.actionAtItemEnd = .pause
    }

    init(saved: SavedSource) throws {
        connection = nil
        plan = nil
        self.saved = saved
        playback = saved.item.playback
        verifiedAt = HostClock.sample().continuousUS
        replay = false
        startMs = saved.item.playback.resumeMs
        dialogue = saved.item.media?.viewer?.dialogue
        files = saved.subtitles.map {
            CatalogTextFile(id: $0.id, format: $0.format, title: $0.title, language: $0.language,
                            forced: $0.forced, preferred: $0.preferred, commentary: $0.commentary,
                            hearingImpaired: $0.sdh)
        }
        let resource = try CatalogResourceLoader(probe: saved.probe, requireCurrent: {
            guard saved.current else { throw NativeRequestError.stale }
        }, read: { try await saved.chunk(first: $0, last: $1) })
        loader = resource
        videoDecoder = saved.item.playback.video && (resource.requiresLocalVideo || saved.item.playback.clipStartMs != nil || !saved.subtitles.isEmpty) ? LocalPlaybackEngine() : nil
        writer = CatalogWriter(saved: saved)
        engine.allowsExternalPlayback = false
        engine.actionAtItemEnd = .pause
    }

    func startListening(title: String, artist: String?, step: (@MainActor (Bool) -> Void)?,
                        upcoming: @escaping @MainActor () async throws -> PreparedRecording?,
                        completed: @escaping @MainActor () -> Void, revoke: @escaping @MainActor () -> Void) {
        guard !started, !stopped, !playback.video, listeningTask == nil else { return }
        listeningTitle = title
        listeningArtist = artist
        changeTrack = step
        self.upcoming = upcoming
        completion = completed
        listeningTask = Task { @MainActor [weak self] in
            await self?.run(revoke)
        }
    }

    private func recordOrder() {
        let now = HostClock.sample().continuousUS
        guard rendered, current, !leaving, !uncertain, publishing == nil, let playingOrder,
              now >= lastQueueCheck + 1_000_000, let plan, let connection else { return }
        lastQueueCheck = now
        guard let call = try? playingOrder.remember(current: connection.grant, plan: plan) else { return }
        publishing = Task { @MainActor [weak self] in
            defer { self?.publishing = nil }
            guard self?.current == true, !Task.isCancelled else { return }
            do {
                let answer = try await connection.send(call)
                if let retry = answer.next, self?.current == true, !Task.isCancelled {
                    _ = try await connection.send(retry)
                }
            } catch {
                // A later tick retries. Queue publication is independent of
                // the clock, the lease renewal and the journal.
            }
        }
    }

    func stop() {
        publishing?.cancel()
        playingOrder = nil
        playAcrossDevices = nil
        queueParty = nil
        guard !stopped else { return }
        if let watchParty, watchParty.catalog === self {
            watchParty.detachVideo(self)
        }
        watchParty = nil
        exitVideo = nil
        stopped = true
        textChoice += 1
        loadingText?.cancel()
        loadingText = nil
        nativeText.removeAll()
        painting?.cancel()
        painting = nil
        artwork = nil
        cover = nil
        videoDecoder?.invalidate()
        listeningTask?.cancel()
        listeningTask = nil
        changeTrack = nil
        completion = nil
        endObservation?.cancel()
        check?.cancel()
        seeking?.cancel()
        save?.cancel()
        onRevoke = nil
        if let media {
            media.beforeRevoke = nil
            if let saved { saved.owner.endCatalogMedia(media) }
            else { connection?.mediaOwner?.endCatalogMedia(media) }
        }
        media = nil
        writer.retire()
        previous?.retire()
        previous = nil
        upcoming = nil
        preparing?.cancel()
        nextItem?.1.retire()
        nextItem = nil
        activeItem = nil
        engine.pause()
        tracks.invalidate()
        audioTracks = []
        subtitles = []
        engine.removeAllItems()
        loader.retire()
    }

    private func invalidate() {
        if stopped { return }
        let callback = onRevoke
        stop()
        callback?()
    }

    private var current: Bool {
        guard !stopped, deadline > HostClock.sample().continuousUS else { return false }
        if let saved { return saved.current }
        guard let connection else { return false }
        return connection.data.featureSession == connection.session &&
            connection.data.repository.bound == connection.session.scope
    }

    /// The owner's verified deadline, the server's lease expiry and the live
    /// probe all limit how long buffered playback can remain on this device.
    private func authorize(_ media: NativeMediaSession, since start: UInt64) throws {
        if let saved {
            guard !stopped, saved.current else { throw NativeRequestError.stale }
            let remaining = saved.item.expiresMs - Int64(Date().timeIntervalSince1970 * 1000)
            deadline = start + UInt64(min(7_000, max(0, remaining))) * 1_000
            try saved.owner.bindSavedMedia(media, key: saved.login, title: saved.item.title.title,
                                           until: deadline, video: playback.video, localDecoder: videoDecoder != nil)
            return
        }
        guard let connection, let plan else { throw NativeRequestError.stale }
        try connection.data.requireCurrent(connection.session)
        guard !stopped, let owner = connection.mediaOwner, let identity = connection.data.verifiedIdentity else {
            throw NativeRequestError.stale
        }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let lease = try plan.resource(current: connection.grant, part: playback.part, nowMs: nowMs)
        deadline = start + UInt64(min(7_000, max(0, lease.expiresMs - nowMs))) * 1_000
        guard deadline > HostClock.sample().continuousUS else { throw NativeRequestError.stale }
        try owner.bindCatalogMedia(media, for: identity, until: deadline, video: playback.video, localDecoder: videoDecoder != nil)
    }

    private func observeEnd(_ item: AVPlayerItem) {
        activeItem = item
        endObservation?.cancel()
        endObservation = Task { @MainActor [weak self, weak item] in
            guard let item else { return }
            for await _ in NotificationCenter.default.notifications(named: AVPlayerItem.didPlayToEndTimeNotification, object: item) {
                guard let self, !Task.isCancelled, self.current, self.rendered,
                      self.activeItem === item else { return }
                if self.nextItem != nil {
                    // This observer is returning. Replacing it must not cancel
                    // the task that authorizes the next recording.
                    self.endObservation = nil
                    self.admitTransition()
                    return
                }
                guard !self.ended else { continue }
                self.writer.finished()
                self.ended = true
                self.completion?()
            }
        }
    }

    /// A seek, a pause or a queue edit invalidates any speculative item.
    /// Do not edit an occurrence while AVFoundation is switching it.
    @discardableResult
    func cancelUpcoming() -> Bool {
        guard !stopped, engine.currentItem === activeItem else { return false }
        preparing?.cancel()
        preparing = nil
        attempted = false
        engine.actionAtItemEnd = .pause
        if let (_, resource, item) = nextItem {
            engine.remove(item)
            resource.retire()
            nextItem = nil
        }
        return true
    }

    private func prepareIfNeeded() {
        guard listening, playing, wantsPlay, !ended, !leaving, !uncertain, seeking == nil,
              previous == nil, duration > seconds, duration - seconds <= 5, engine.rate >= 1,
              let upcoming, let activeItem, !attempted, engine.currentItem === activeItem else { return }
        attempted = true
        preparing = Task { @MainActor [weak self, weak activeItem] in
            guard let next = try? await upcoming(), !Task.isCancelled, let self, let activeItem,
                  self.current, self.playing, self.wantsPlay, !self.ended, !self.leaving, !self.uncertain,
                  self.engine.currentItem === activeItem, self.activeItem === activeItem,
                  self.duration - self.seconds > 0.1, !next.playback.video,
                  self.validThroughEnd(next),
                  let connection = self.connection,
                  let resource = try? CatalogResourceLoader(connection: connection, plan: next.plan,
                                                           part: next.playback.part, probe: next.probe) else { return }
            let item = AVPlayerItem(asset: resource.asset)
            item.preferredForwardBufferDuration = 3
            guard self.engine.canInsert(item, after: activeItem) else { resource.retire(); return }
            self.nextItem = (next, resource, item)
            self.engine.insert(item, after: activeItem)
            self.engine.actionAtItemEnd = .advance
        }
    }

    private func validThroughEnd(_ next: PreparedRecording) -> Bool {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        guard let connection, let lease = try? next.plan.resource(current: connection.grant, part: next.playback.part, nowMs: nowMs)
        else { return false }
        let remaining = min(5, max(0, duration - seconds))
        return lease.expiresMs - nowMs > Int64(remaining * 1_000) + 500 &&
            next.verifiedAt + 6_500_000 > HostClock.sample().continuousUS + UInt64(remaining * 1_000_000)
    }

    private func admitTransition() {
        guard !stopped, let (next, resource, item) = nextItem, engine.currentItem === item else { return }
        guard current, let connection, let media, previous == nil, !leaving, rendered, !uncertain,
              next.verifiedAt + 7_000_000 > HostClock.sample().continuousUS,
              item.status != .failed, next.commit() else { invalidate(); return }
        engine.actionAtItemEnd = .pause
        nextItem = nil
        preparing = nil
        attempted = false
        itemNumber += 1
        playbackInstance = UUID()
        loader.retire()
        loader = resource
        plan = next.plan
        playback = next.playback
        listeningTitle = next.title
        listeningArtist = next.artist
        engine.volume = next.trim
        writer.finished()
        previous = writer
        writer = CatalogWriter(connection: connection, plan: next.plan, playback: playback)
        rendered = false
        ready = false
        playing = false
        needsFlush = false
        seconds = 0
        duration = 0
        ended = false
        observeEnd(item)
        media.transitionListening(title: next.title, artist: next.artist)
        updateCover()
        do { try authorize(media, since: next.verifiedAt) }
        catch { invalidate() }
    }

    /// The final receipt for the prior track belongs to its original plan,
    /// even if a write was in flight when the output switched.
    private func settlePrevious(retry: Bool) async throws -> Bool {
        guard let previous else { return true }
        if previous.uncertain {
            guard retry, try await previous.save(flush: true, retry: true) else { return false }
        }
        guard try await previous.save(flush: true), current else { return false }
        previous.retire()
        self.previous = nil
        return true
    }

    func run(_ revoke: @escaping @MainActor () -> Void) async {
        guard !started, !stopped else { return }
        started = true
        onRevoke = revoke
        let media = NativeMediaSession(player: engine, command: { [weak self] command in
            guard let self, self.current else { return }
            if let session = self.channelSession {
                switch command {
                case .play: session.resume()
                case .pause:
                    self.pause()
                    session.paused(self.programmePosition)
                case .seek(let seconds): self.seek(seconds)
                }
                return
            }
            if let party = self.watchParty, party.controlling {
                switch command {
                case .play: party.setPlaying(true)
                case .pause: party.setPlaying(false)
                case .seek(let seconds): party.seek(to: seconds)
                }
                return
            }
            switch command {
            case .play: self.play()
            case .pause: self.pause()
            case .seek(let seconds): self.seek(seconds)
            }
        }, observation: { _ in })
        if let listeningTitle {
            media.configureListening(title: listeningTitle, artist: listeningArtist, changeTrack: changeTrack)
        }
        self.media = media
        do { try authorize(media, since: verifiedAt) }
        catch { invalidate(); return }
        media.beforeRevoke = { [weak self] in
            self?.videoDecoder?.invalidate()
            Task { @MainActor in self?.invalidate() }
        }
        check = Task { @MainActor [weak self, weak media] in
            do {
                while !Task.isCancelled {
                    try await Task.sleep(for: .seconds(2))
                    guard let self, let media, self.current else { return }
                    let start = HostClock.sample().continuousUS
                    let checking = self.loader
                    do { try await checking.check() }
                    catch { if checking === self.loader { throw error } }
                    guard checking === self.loader else { continue }
                    guard self.current else { self.invalidate(); return }
                    try self.authorize(media, since: start)
                    if self.ready && !self.ended { try self.videoDecoder?.renew(validFor: self.remaining) }
                }
            } catch { if !Task.isCancelled { self?.invalidate() } }
        }
        if let videoDecoder {
            await runVideo(videoDecoder)
            return
        }
        let item = AVPlayerItem(asset: loader.asset)
        item.preferredForwardBufferDuration = 3
        engine.insert(item, after: nil)
        observeEnd(item)
        updateCover()
        while !Task.isCancelled && !stopped {
            guard current else { invalidate(); return }
            admitTransition()
            guard let item = activeItem, engine.currentItem === item else { invalidate(); return }
            if let (next, _, queued) = nextItem,
               queued.status == .failed || engine.rate < 1 || !validThroughEnd(next) {
                cancelUpcoming()
            }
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
                    if playback.video {
                        await prepareTracks(item)
                        guard current, activeItem === item else { invalidate(); return }
                    }
                    let total = item.duration.seconds
                    if total.isFinite && total > 0 { duration = total }
                    ready = true
                    if itemNumber == 0, let startMs, startMs > 0, duration <= 0 || Double(startMs) < duration * 1000 {
                        seek(Double(startMs) / 1000)
                    } else if itemNumber == 0, startMs == nil, !replay, let resume = playback.resumeMs, resume > 0 {
                        seek(Double(resume) / 1_000)
                    } else if wantsPlay { play() }
                }
                let wasPlaying = playing
                playing = engine.timeControlStatus == .playing
                if playing { rendered = true }
                if !leaving, sleepDue?() == true { pause() }
                recordOrder()
                if wasPlaying && !playing { needsFlush = true }
                sample()
                if rendered && !playing && duration > 0 && seconds >= duration {
                    writer.observe(0)
                    wantsPlay = false
                }
                prepareIfNeeded()
                persistIfReady()
            }
            do { try await Task.sleep(for: .milliseconds(250)) } catch { break }
        }
        stop()
    }


    private func persistIfReady() {
        if !writer.saving && !uncertain && !leaving && save == nil {
            let flush = needsFlush
            needsFlush = false
            save = Task { @MainActor [weak self] in
                guard let self else { return }
                defer { self.save = nil }
                do {
                    if self.previous != nil {
                        if try await self.settlePrevious(retry: false) == false { self.pause() }
                    } else if try await self.writer.save(flush: flush) == false { self.pause() }
                } catch { if !Task.isCancelled { self.invalidate() } }
            }
        }
    }

    private var remaining: Duration {
        let now = HostClock.sample().continuousUS
        return .microseconds(Int64(clamping: deadline > now ? deadline - now : 0))
    }

    private func runVideo(_ decoder: LocalPlaybackEngine) async {
        let input = loader.localInput()
        defer { input.invalidate() }
        do {
            let header = try await withTaskCancellationHandler {
                try await Task.detached {
                    try input.read(offset: 0, count: 4096)
                }.value
            } onCancel: { input.invalidate() }
            guard current && !Task.isCancelled else { invalidate(); return }
            let container = try LocalMediaContainer.detect(header)
            decoder.onFailure = { [weak self] error in
                guard let self else { return }
                if error == .revoked { self.invalidate(); return }
                self.videoFailure()
            }
            decoder.onObservation = { [weak self] value in
                guard let self, self.current, !self.ended else { return }
                if let total = value.durationUS { self.duration = Double(total) / 1_000_000 }
                guard self.ready else { return }
                self.media?.observeCatalogVideo(value)
                if self.playing && !value.playing { self.needsFlush = true }
                self.playing = value.playing
                // Ignore preroll, paused seek feedback and stale stop clocks.
                if value.playing {
                    self.rendered = true
                    self.seconds = Double(value.positionUS) / 1_000_000
                    self.writer.observe(value.positionUS / 1_000)
                }
                if value.ended && self.rendered {
                    self.writer.finished()
                    self.ended = true
                    self.ready = false
                    self.needsFlush = true
                    self.wantsPlay = false
                }
            }
            var clip: Range<UInt64>?
            if let start = playback.clipStartMs {
                guard let length = playback.durationMs, length > 0, start <= UInt64.max - length else {
                    throw LocalMediaError.invalidRange
                }
                clip = start..<(start + length)
                duration = Double(length) / 1_000
            }
            try await decoder.prepare(source: input, container: container, validFor: remaining, clip: clip,
                                      authorization: { !input.failed })
            guard current && !Task.isCancelled else { invalidate(); return }
            try decoder.renew(validFor: remaining)
            if let dialogue {
                func candidates(_ tracks: [NativePlaybackTrack]) -> [DialogueTrack] {
                    tracks.map { DialogueTrack(id: $0.id, language: $0.language, title: $0.name,
                                               preferred: $0.selected, forced: false) }
                }
                if let choice = selectDialogue(code: dialogue, audio: candidates(decoder.audioTracks),
                                               subtitles: candidates(decoder.subtitleTracks) + files.compactMap { file -> DialogueTrack? in
                    if file.commentary == true { return nil }
                    return DialogueTrack(id: file.key, language: file.language, title: file.name,
                                         preferred: file.preferred == true, forced: file.forced == true)
                }) {
                    do {
                        if let selected = choice.audio { try decoder.selectAudio(id: selected) }
                        if let file = files.first(where: { $0.key == choice.subtitle }) {
                            try await loadText(file, in: decoder, turn: textChoice)
                            guard current, !Task.isCancelled else { invalidate(); return }
                        } else { try decoder.selectSubtitle(id: choice.subtitle) }
                        if choice.missingDialogue {
                            languageNotice = "Full dialogue subtitles unavailable. Check the track menu."
                        } else if choice.missingAudio {
                            languageNotice = "Preferred audio unavailable. Check the track menu."
                        }
                    } catch { languageNotice = "Unable to apply preferred tracks." }
                }
            }
            refreshTracks()
            ready = true
            if let requested = startMs ?? (replay ? nil : playback.resumeMs), requested > 0,
               duration <= 0 || Double(requested) < duration * 1_000 {
                seek(Double(requested) / 1_000)
            } else if wantsPlay { play() }
        } catch {
            if !current || Task.isCancelled { invalidate(); return }
            videoFailure()
        }
        while !Task.isCancelled && !stopped {
            guard current else { invalidate(); return }
            if !leaving, sleepDue?() == true { pause() }
            if rendered { persistIfReady() }
            do { try await Task.sleep(for: .milliseconds(250)) } catch { break }
        }
        stop()
    }

    private func videoFailure() {
        ready = false
        playing = false
        videoDecoder?.invalidate()
        errorMessage = "This video could not be decoded. Check the format and server connection."
    }

    private func prepareTracks(_ item: AVPlayerItem) async {
        do {
            try await tracks.prepare(item: item) { [weak self] in
                MainActor.assumeIsolated { self?.current == true }
            }
            guard current, activeItem === item else { return }
            if let dialogue, let selected = try tracks.applyDialogue(code: dialogue) {
                if selected.missingDialogue {
                    languageNotice = "Full dialogue subtitles unavailable. Check the track menu."
                } else if selected.missingAudio {
                    languageNotice = "Preferred audio unavailable. Check the track menu."
                }
            }
        } catch {
            if dialogue != nil { languageNotice = "Unable to apply preferred tracks." }
        }
        refreshTracks()
    }

    private func refreshTracks() {
        guard current else { return }
        if let videoDecoder {
            audioTracks = videoDecoder.audioTracks
            let native = videoDecoder.subtitleTracks
            subtitles = native.filter { !nativeText.values.contains($0.id) } + files.map { file in
                let selected = native.contains { $0.selected && $0.id == nativeText[file.key] }
                return NativePlaybackTrack.file(id: file.key, name: file.name, language: file.language, selected: selected)
            }
            permitsOff = true
            return
        }
        audioTracks = tracks.audioTracks
        subtitles = tracks.subtitleTracks
        permitsOff = tracks.canDisableSubtitles
    }

    private func loadText(_ file: CatalogTextFile, in decoder: LocalPlaybackEngine, turn: Int) async throws {
        guard current, !leaving, !Task.isCancelled, textChoice == turn else { return }
        if let known = nativeText[file.key] {
            try decoder.selectSubtitle(id: known)
            return
        }
        let data: Data
        if let saved {
            guard saved.current, let track = saved.subtitles.first(where: { $0.id == file.id }) else {
                throw NativeRequestError.stale
            }
            data = Data(track.contents.utf8)
        } else if let plan, let connection {
            data = try await connection.subtitleBytes(plan, part: playback.part, file: file)
        } else { throw NativeRequestError.stale }
        guard current, !leaving, !Task.isCancelled, textChoice == turn else { return }
        let loaded = try await decoder.addCatalogSubtitles(data, fileExtension: file.format)
        guard current, !leaving, !Task.isCancelled else { return }
        nativeText[file.key] = loaded
    }

    func selectTrack(audio: Bool, id: String?) {
        guard current, ready, !leaving, !uncertain else { return }
        if !audio {
            textChoice += 1
            if let decoder = videoDecoder, let file = files.first(where: { $0.key == id }) {
                let previous = loadingText, turn = textChoice
                // Only one VLC slave may be attaching when its id is learned.
                loadingText = Task { @MainActor [weak self] in
                    await previous?.value
                    guard let self, self.current, !self.leaving, self.textChoice == turn else { return }
                    do {
                        try await self.loadText(file, in: decoder, turn: turn)
                        guard self.current, self.textChoice == turn else { return }
                        self.languageNotice = nil
                    } catch {
                        guard self.current, self.textChoice == turn else { return }
                        self.languageNotice = "This subtitle file is unavailable. Reopen the video after replacing the file."
                    }
                    self.refreshTracks()
                }
                return
            }
        }
        do {
            if let videoDecoder {
                if audio, let id { try videoDecoder.selectAudio(id: id) }
                else if !audio { try videoDecoder.selectSubtitle(id: id) }
            } else if audio, let id { try tracks.selectAudio(id: id) }
            else if !audio { try tracks.selectSubtitle(id: id) }
            languageNotice = nil
        } catch { languageNotice = "This track is unavailable on the current device." }
        refreshTracks()
    }

    // UI-only samples never advance the journal. Freeze during a seek or
    // a hand-off until this occurrence owns the ready decoder again.
    private var measuredPosition: Double? {
        guard current, ready, seeking == nil, engine.currentItem === activeItem,
              engine.currentItem?.status == .readyToPlay else { return nil }
        let measured = engine.currentTime().seconds
        guard measured.isFinite, measured >= 0, measured < Double(Int64.max) / 1000 else { return nil }
        return measured
    }

    var lyricSeconds: Double {
        guard foreground, playing, !ended, !leaving, videoDecoder == nil else { return seconds }
        return measuredPosition ?? seconds
    }

    private func sample() {
        guard let measured = measuredPosition else { return }
        seconds = measured
        // Ready and the initial seek can both precede audio admission. A
        // rejected start must leave the previous position intact on exit.
        guard rendered else { return }
        writer.observe(ended || (duration > 0 && measured >= duration) ? 0 : UInt64(measured * 1000))
    }

    func sceneActive(_ value: Bool) {
        foreground = value
        if !value && !listening {
            if watchParty?.controlling == true { watchParty?.browse() }
            pause()
        }
    }

    func play() {
        guard current, ready, foreground || listening, !uncertain, !leaving, let media else { return }
        ended = false
        wantsPlay = true
        if duration > 0 && seconds >= duration { seek(0); return }
        let activated = saved.map { $0.owner.activateSavedAudio(media, key: $0.login) }
            ?? (connection?.mediaOwner?.activateCatalogAudio(media) == true)
        guard activated else {
            errorMessage = "Audio output unavailable. Check the device and try Play again."
            return
        }
        errorMessage = nil
        if let videoDecoder {
            do { try videoDecoder.play() } catch { invalidate() }
            return
        }
        if watchParty?.controlling == true { engine.playImmediately(atRate: partyRate) }
        else { engine.play() }
    }

    func pause() {
        admitTransition()
        cancelUpcoming()
        wantsPlay = false
        videoDecoder?.pause()
        engine.pause()
        guard ready else { return }
        sample()
        needsFlush = true
    }

    func seek(_ value: Double) {
        guard current, ready, !leaving, !uncertain, value.isFinite,
              value >= 0, value < Double(Int64.max) / 1_000, cancelUpcoming() else { return }
        writer.discontinuity()
        let target = duration > 0 ? min(max(0, duration - 0.05), value) : value
        if let videoDecoder {
            do {
                try videoDecoder.seek(seconds: target)
                seconds = target
                if wantsPlay && !playing { play() }
            } catch { errorMessage = "The player could not seek to this position." }
            return
        }
        engine.pause()
        seeking?.cancel()
        seeking = Task { @MainActor [weak self] in
            guard let self else { return }
            let time = CMTime(seconds: target, preferredTimescale: 1000)
            let complete = await self.engine.seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero)
            guard !Task.isCancelled, self.current else { return }
            self.seeking = nil
            if complete {
                if self.playback.video { self.tracks.wentBack(to: target) }
                self.sample()
                self.needsFlush = true
                if self.wantsPlay { self.play() }
            } else { self.errorMessage = "The player could not seek to this position." }
        }
    }

    func finish() async -> Bool {
        guard !leaving, current, cancelUpcoming() else { return false }
        leaving = true
        defer { leaving = false }
        pause()
        await seeking?.value
        await save?.value
        guard current else { return false }
        sample()
        do {
            guard try await settlePrevious(retry: true) else { return false }
            if writer.uncertain {
                guard try await writer.save(flush: true, retry: true) else { return false }
            }
            return try await writer.save(flush: true, settle: true)
        } catch {
            invalidate()
            return false
        }
    }
}
