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
}

extension ChannelEngine {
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
    private(set) var changing = true
    private(set) var done = false
    private var closing = false
    private var requestActive = false
    private var shouldResume = false
    private var pauseRequested = false
    private var queued: ChannelControl?
    @ObservationIgnored private var last: NativeChannelPosition?
    private var sequence: UInt64 = 0
    private var engine: UInt64 = 0
    private var lastSent: ContinuousClock.Instant?
    private var lastPosition: UInt64?
    private var loadError: String?

    init(title: String, caller: CallerToken, port: any ChannelPlaybackPort, player: any ChannelEngine) {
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

    func navigate(_ action: ChannelControl, position: NativeChannelPosition?) {
        guard allows(action) else { return }
        remember(position)
        submit(action)
    }

    func ended(_ position: NativeChannelPosition?) {
        guard !done, !closing, let launch else { return }
        guard let position, position.id == launch, position.ended else {
            loadError = "The player couldn’t confirm the end of this programme. Your last saved position is kept."
            close(position)
            return
        }
        remember(position)
        submit(.ended)
    }

    func failed(_ position: NativeChannelPosition?, interrupted: Bool = false, saying reason: String? = nil) {
        remember(position)
        guard !closing, !done else { return }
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
        let value = sample(for: action)
        Task { @MainActor in
            do {
                let receipt = try await port.control(action, sample: value)
                await accepted(receipt, for: action)
            } catch {
                interrupted()
            }
        }
    }

    private func accepted(_ receipt: ChannelPlaybackView, for action: ChannelControl?) async {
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
                let (subject, name) = try await port.resolve(item)
                requestActive = false
                guard !closing, let player else { release(); return }
                launch = UUID()
                engine = UInt64.random(in: 1...UInt64(Int64.max))
                changing = false
                let request = DetailPlayRequest(target: .media(media: subject.media, progress: .absent),
                                                subject: subject, start: .at(seconds: Double(receipt.startMs) / 1_000),
                                                mpv: false, caller: caller, title: name)
                player.playConfirmed(self, request: request)
            } catch {
                if !closing, !done, receipt.session.kind == .finite, let player {
                    let id = UUID()
                    launch = id
                    if let browser = try? await player.resolveLibrary(self, item: item, position: receipt.startMs, launch: id) {
                        guard acceptsLibrary(id), let video = browser.screen.playback else {
                            browser.close()
                            requestActive = false
                            if closing { release() }
                            return
                        }
                        requestActive = false
                        engine = UInt64.random(in: 1...UInt64(Int64.max))
                        changing = false
                        video.channelSession = self
                        library = browser
                        return
                    }
                    launch = nil
                }
                requestActive = false
                if closing { release(); return }
                loadError = "This programme is no longer available. Refresh Channels to check the lineup."
                submit(.loadFailed)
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

    private func interrupted() {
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
