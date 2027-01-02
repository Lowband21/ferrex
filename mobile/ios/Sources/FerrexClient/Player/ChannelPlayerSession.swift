import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

@MainActor
protocol ChannelEngine: AnyObject {
    func playConfirmed(_ session: ChannelPlayerSession, request: DetailPlayRequest)
    func resolveLibrary(_ session: ChannelPlayerSession, item: ContentId, position: UInt64, launch: UUID) async throws -> CatalogBrowser
    func resumeConfirmed(_ session: ChannelPlayerSession)
    func channelFinished(_ session: ChannelPlayerSession, failure: String?)
    /// The channel waits for the server: find out now whether it is back.
    func lookForServer()
}

extension ChannelEngine {
    func lookForServer() {}
    func resolveLibrary(_ session: ChannelPlayerSession, item: ContentId, position: UInt64, launch: UUID) async throws -> CatalogBrowser {
        throw ChannelDeliveryError.changed
    }
}

/// A single serial chain of receipts owns one playback layer. In particular,
/// no heartbeat may race Next, and a late response after Close may release
/// the selection but cannot start another file.
@MainActor
@Observable
final class ChannelPlayerSession {
    let title: String
    let caller: CallerToken
    private let port: any ChannelPlaybackPort
    @ObservationIgnored private weak var player: (any ChannelEngine)?
    private(set) var view: ChannelPlaybackView?
    private(set) var lineupRevision: UInt64 = 0
    private(set) var launch: UUID?
    var rendererID: String? { port.rendererID }
    private(set) var library: CatalogBrowser?
    func acceptsLibrary(_ id: UUID) -> Bool { !closing && !done && id == launch }
    private func stopLibrary() {
        library?.close()
        library = nil
    }
    /// What the library plays in this slot, and from where.
    @ObservationIgnored private var libraryTitle: (item: ContentId, startMS: UInt64)?
    /// It was lost, and is opened once more before anything else happens.
    @ObservationIgnored private var reopens = false
    @ObservationIgnored private var losses: [ContinuousClock.Instant] = []
    private(set) var changing = true
    /// It goes on only with the answer of a server that is away.
    private(set) var awaitsServer = false
    private(set) var done = false
    private var closing = false
    private var requestActive = false
    private var shouldResume = false
    private var pauseRequested = false
    private var queued: ChannelControl?
    /// Nobody has answered this one yet. It goes first, before anything else is sent.
    private var unanswered: ChannelControl?
    @ObservationIgnored private let patience: PlayerController.Patience
    @ObservationIgnored private var last: NativeChannelPosition?
    private var sequence: UInt64 = 0
    private var engine: UInt64 = 0
    private var lastSent: ContinuousClock.Instant?
    private var lastPosition: UInt64?
    private var loadError: String?

    init(title: String, caller: CallerToken, port: any ChannelPlaybackPort, player: any ChannelEngine,
         patience: PlayerController.Patience = .init()) {
        self.patience = patience
        self.title = title
        self.caller = caller
        self.port = port
        self.player = player
    }

    func begin(_ action: ChannelTune) {
        guard !requestActive, !done, view == nil else { return }
        requestActive = true
        Task { @MainActor in
            do {
                if closing { complete(); return }
                let receipt = try await port.tune(action)
                await accepted(receipt, for: nil)
            } catch {
                interrupted()
            }
        }
    }

    func observed(_ position: NativeChannelPosition?, now: ContinuousClock.Instant = .now) {
        remember(position)
        guard !closing, !done, !requestActive, !changing, view?.session.phase == .playing,
              let last, !last.ended, last.positionMS != lastPosition else { return }
        guard let lastSent else { self.lastSent = now; return }
        if now - lastSent >= .seconds(10) { submit(.checkpoint) }
    }

    func paused(_ position: NativeChannelPosition?) {
        shouldResume = false
        pauseRequested = true
        remember(position)
        guard !closing, !done, !changing, last != nil, view?.session.phase == .playing else { return }
        submit(port.retainedResume ? .pause : .checkpoint)
    }

    /// If the server retired this ticket at pause, keep the prepared engine
    /// paused until the same occurrence has been acknowledged again.
    func resume() {
        guard !closing, !done else { return }
        pauseRequested = false
        if changing {
            // Auto-resume from a short interruption can beat the Pause receipt.
            shouldResume = true
            return
        }
        if view?.session.phase == .paused { submit(.resume) }
        else { player?.resumeConfirmed(self) }
    }

    var endsLineup: Bool { view?.session.kind == .finite && port.lastInLineup }

    var advanceLabel: String {
        guard view?.session.kind == .finite else { return "Next turn" }
        return endsLineup ? "Skip last title" : "Next title"
    }

    func playerOrder() async throws -> PlayerChannelOrder {
        guard !done, !closing, let launch else { throw ChannelDeliveryError.changed }
        let revision = lineupRevision
        let order = try await port.playerOrder()
        guard !done, !closing, self.launch == launch, lineupRevision == revision else { throw ChannelDeliveryError.changed }
        return order
    }

    func allows(_ action: ChannelControl) -> Bool {
        guard !closing, !done, !changing, let view, launch != nil else { return false }
        switch action {
        case .next: return view.canNext
        case .previous: return view.canPrevious
        case .skipTurn: return view.canSkipTurn
        default: return false
        }
    }

    @discardableResult
    func navigate(_ action: ChannelControl, position: NativeChannelPosition?) -> Bool {
        guard allows(action) else { return false }
        remember(position)
        stopLibrary()
        submit(action)
        return true
    }

    func ended(_ position: NativeChannelPosition?) {
        guard !done, !closing, let launch else { return }
        guard let position, position.id == launch, position.ended else {
            loadError = "The player couldn’t confirm the end of this programme. Your last saved position is kept."
            close(position)
            return
        }
        remember(position)
        stopLibrary()
        submit(.ended)
    }

    /// A title from the library stops within seconds once nobody confirms any more that it may play. It keeps its slot,
    /// and goes on from where it was when the server is back. If it may not play, that answer comes to its opening.
    func lost(_ position: NativeChannelPosition?, now: ContinuousClock.Instant = .now) {
        remember(position)
        guard !closing, !done, library != nil, let title = libraryTitle else { return }
        stopLibrary()
        losses.removeAll { $0.duration(to: now) > .seconds(60) }
        guard losses.count < 3 else { return failed(nil, interrupted: true) }
        losses.append(now)
        var start = last?.positionMS ?? title.startMS
        // An end that could not be saved comes once more, after the last seconds before it.
        if let duration = last?.durationMS { start = min(start, duration > 5_000 ? duration - 5_000 : 0) }
        libraryTitle = (title.item, start)
        reopens = true
        changing = true
        if !requestActive { reopen() }
    }

    func failed(_ position: NativeChannelPosition?, interrupted: Bool = false, saying reason: String? = nil) {
        remember(position)
        guard !closing, !done else { return }
        // The server has been away for a while already, and so the title is not to blame.
        if unanswered != nil { return self.interrupted() }
        loadError = reason ?? (interrupted
            ? "Playback stopped before the end. Retry this title in Channels."
            : "This programme couldn’t play. Refresh Channels to check availability.")
        // A pending checkpoint must settle first. Do not close the ticket
        // on a short stream or pass its last position off as an ending.
        if launch != nil && (last == nil || (interrupted && !changing && view?.session.phase == .playing)) {
            submit(.loadFailed)
        }
        else { close(position) }
    }

    func close(_ position: NativeChannelPosition?) {
        guard !closing, !done else { return }
        remember(position)
        closing = true
        stopLibrary()
        changing = true
        queued = nil
        if !requestActive { release() }
    }

    private func remember(_ position: NativeChannelPosition?) {
        guard let position, position.id == launch, position.durationMS != 0,
              position.positionMS <= (position.durationMS ?? UInt64.max) else { return }
        last = position
    }

    private func release() {
        guard view?.canExit == true else { complete(); return }
        submit(.exit)
    }

    private func sample(for action: ChannelControl) -> ChannelSample? {
        guard action != .loadFailed, action != .resume, view?.session.phase == .playing,
              let last, last.id == launch else { return nil }
        sequence &+= 1
        lastSent = .now
        lastPosition = last.positionMS
        return ChannelSample(engine: engine, sequence: sequence, positionMs: last.positionMS, durationMs: last.durationMS)
    }

    private func submit(_ action: ChannelControl) {
        guard !done else { return }
        if action != .checkpoint { changing = true }
        guard !requestActive else {
            // End and user controls take priority over a slow periodic update.
            if queued == nil || action != .checkpoint { queued = action }
            return
        }
        requestActive = true
        guard let unanswered else { return send(action, sample: sample(for: action)) }
        if action != .checkpoint { queued = action }
        lastSent = .now
        send(unanswered, sample: nil)
    }

    private func send(_ action: ChannelControl, sample: ChannelSample?) {
        let repeated = unanswered != nil
        Task { @MainActor in
            do {
                // A title that did not play while the server was away may play once it is back. Nobody tells the server
                // then that it is broken.
                let receipt = try await outlast(while: { awaited && action != .loadFailed && queued != .loadFailed }) { again in
                    try await again || repeated ? port.again() : port.control(action, sample: sample)
                }
                unanswered = nil
                await accepted(receipt, for: action)
            } catch ChannelDeliveryError.away where !awaited {
                // What plays goes on without it, and the next report sends it again.
                unanswered = action
                requestActive = false
            } catch {
                interrupted()
            }
        }
    }

    /// Somebody waits for the answer, other than to a place that is only saved along the way.
    private var awaited: Bool { changing || closing || queued != nil }

    /// Asks a server that is away again for as long as its answer is needed. One that restarts is back within a minute or so.
    private func outlast<Answer>(while needed: @MainActor () -> Bool,
                                 _ ask: @MainActor (_ again: Bool) async throws -> Answer) async throws -> Answer {
        var absence = PlayerController.Absence()
        defer { if awaitsServer { awaitsServer = false } }
        while true {
            do {
                return try await ask(absence.tries > 0)
            } catch ChannelDeliveryError.away {
                guard !done, needed(), let pause = absence.pause(patience) else { throw ChannelDeliveryError.away }
                if !awaitsServer { awaitsServer = true }
                player?.lookForServer()
                try await Task.sleep(for: pause)
            }
        }
    }

    private func accepted(_ receipt: ChannelPlaybackView, for action: ChannelControl?) async {
        guard !done else { return }
        view = receipt
        lineupRevision = port.lineupRevision
        if action == .exit { complete(); return }
        if action == .loadFailed {
            // Retain the server's needs-attention state for an explicit retry.
            complete()
            return
        }
        if let item = receipt.load {
            // Neither a position nor a queued control belongs to the new occurrence.
            stopLibrary()
            libraryTitle = nil
            losses = []
            queued = nil
            launch = nil
            last = nil
            pauseRequested = false
            shouldResume = false
            lastSent = nil
            lastPosition = nil
            sequence = 0
            if closing { requestActive = false; release(); return }
            do {
                let (subject, name) = try await outlast(while: { !closing }) { _ in try await port.resolve(item) }
                requestActive = false
                guard !closing, let player else { release(); return }
                launch = UUID()
                engine = UInt64.random(in: 1...UInt64(Int64.max))
                changing = false
                let request = DetailPlayRequest(target: .media(media: subject.media, progress: .absent),
                                                subject: subject, start: .at(seconds: Double(receipt.startMs) / 1_000),
                                                mpv: false, caller: caller, title: name)
                player.playConfirmed(self, request: request)
            } catch ChannelDeliveryError.away {
                requestActive = false
                if closing { release() } else { interrupted() }
            } catch {
                guard !closing, !done, receipt.session.kind == .finite else { unavailable(); return }
                let id = UUID()
                launch = id
                engine = UInt64.random(in: 1...UInt64(Int64.max))
                libraryTitle = (item, receipt.startMs)
                _ = await openLibrary(id)
            }
            return
        }
        requestActive = false
        if closing { release(); return }
        if let queued {
            self.queued = nil
            submit(queued)
            return
        }
        if reopens { reopen(); return }
        switch action {
        case .checkpoint, .pause:
            changing = false
            if shouldResume {
                shouldResume = false
                resume()
            }
        case .resume:
            changing = false
            shouldResume = false
            if pauseRequested { paused(last) }
            else { player?.resumeConfirmed(self) }
        default:
            // Waiting for new episodes, exhausted, or an unavailable item.
            // The guide will explain the new state after a fresh read.
            complete()
        }
    }

    /// Opens the library's title of this slot, for the first time or once more.
    private func openLibrary(_ id: UUID) async -> CatalogPlayer? {
        guard let title = libraryTitle else { return nil }
        let browser: CatalogBrowser
        do {
            browser = try await outlast(while: { !closing }) { _ in
                guard let player else { throw ChannelDeliveryError.changed }
                return try await player.resolveLibrary(self, item: title.item, position: title.startMS, launch: id)
            }
        } catch ChannelDeliveryError.away where !closing {
            interrupted()
            return nil
        } catch {
            unavailable()
            return nil
        }
        guard acceptsLibrary(id), let video = browser.screen.playback else {
            browser.close()
            unavailable()
            return nil
        }
        requestActive = false
        changing = false
        video.channelSession = self
        library = browser
        return video
    }

    private func reopen() {
        reopens = false
        guard let launch else { return }
        requestActive = true
        Task { @MainActor in
            guard let video = await openLibrary(launch) else { return }
            // Whoever paused it finds it paused, and the server hears of it if it has not yet.
            if pauseRequested || view?.session.phase == .paused { video.pause() }
            if pauseRequested { paused(last) }
            else if shouldResume {
                shouldResume = false
                resume()
            }
        }
    }

    /// Neither the player nor the library has this title.
    private func unavailable() {
        requestActive = false
        if closing { release(); return }
        launch = nil
        loadError = "This programme is no longer available. Refresh Channels to check the lineup."
        submit(.loadFailed)
    }

    /// Nobody knows how far the server has followed. It is asked again from the guide.
    func interrupted() {
        loadError = "Playback couldn’t be confirmed. Refresh Channels to check your saved position."
        complete(uncertain: true)
    }

    private func complete(uncertain: Bool = false) {
        guard !done else { return }
        done = true
        stopLibrary()
        requestActive = false
        launch = nil
        queued = nil
        port.finished(uncertain: uncertain)
        player?.channelFinished(self, failure: loadError)
    }
}
