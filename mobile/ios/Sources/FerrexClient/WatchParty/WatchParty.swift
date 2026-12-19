import Foundation
import Observation
import FerrexFoundation
import FerrexPresentationCore
import FerrexRemoteCoreFfi

/// The party lives beside the player, independent of a sheet's lifetime.
/// Rust admits membership, orders updates and owns every timing decision.
@MainActor
@Observable
final class WatchParty {
    private static let empty = PartyView(available: false, joining: false, reconnecting: false,
                                         current: nil, rooms: [], problem: nil)
    private(set) var state = WatchParty.empty
    private(set) var showing = false
    private(set) var notice: String?
    private(set) var resolving = false
    private(set) var unsupported = false
    private(set) var code = ""

    private struct Origin {
        let generation: Int
        let caller: CallerToken
        let started: UInt64
    }
    @ObservationIgnored private weak var player: PlayerController?
    @ObservationIgnored private let records: any DetailRecordSource
    @ObservationIgnored private let caller: @MainActor () -> CallerToken?
    @ObservationIgnored private let now: @MainActor () -> UInt64
    @ObservationIgnored private let link: WatchPartyLink
    @ObservationIgnored private var client: PartyClientHandle
    @ObservationIgnored private var output: WatchPartyOutput?
    @ObservationIgnored private var origin: Origin?
    @ObservationIgnored private var load: Task<Void, Never>?
    @ObservationIgnored private var pending: DetailPlaybackSubject?
    @ObservationIgnored private var ticker: Task<Void, Never>?
    @ObservationIgnored private var lastTick: UInt64 = 0

    init(player: PlayerController, records: any DetailRecordSource, link: WatchPartyLink,
         now: @escaping @MainActor () -> UInt64, caller: @escaping @MainActor () -> CallerToken?) {
        self.player = player
        self.records = records
        self.link = link
        self.caller = caller
        self.now = now
        client = PartyClientHandle(run: link.run)
        link.receive = { [weak self] input in self?.step(input) }
    }

    var room: PartySnapshot? { state.current }
    var playingHere: Bool { player?.presented == true }
    var controlling: Bool { room != nil && output?.current == true }
    var canHost: Bool {
        guard let player, player.partySource != nil, player.engine != nil else { return false }
        return player.status == .playing || player.status == .paused
    }
    var canControl: Bool {
        guard let room, !state.reconnecting else { return false }
        return room.code != nil || (room.shared && !room.waiting)
    }
    var checking: Bool { state.joining || resolving }

    func open() {
        showing = true
        notice = nil
        startTicker()
        if room == nil && !checking && state.available { refresh() }
    }

    func dismiss() {
        if (room == nil && state.joining) || resolving { retire() }
        showing = false
        code = ""
    }

    func edit(_ value: String) {
        code = String(value.uppercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.prefix(6))
        notice = nil
    }

    func refresh() { request(.discover) }

    func start() {
        guard let player, canHost, let source = player.partySource,
              let seconds = player.position?.seconds, let us = WatchPartyOutput.microseconds(seconds) else {
            notice = "Start a movie or episode on this screen first."
            return
        }
        request(.create(target: source.partyTarget, positionUs: us, shared: true))
    }

    func join(own: String? = nil) {
        guard let player, !checking, room == nil, let caller = caller() else { return }
        if own == nil && (code.count != 6 || !code.allSatisfy({ "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains($0) })) {
            notice = "Enter all six characters. Codes don’t use I, O, 0 or 1."
            return
        }
        origin = Origin(generation: player.playbackGeneration, caller: caller, started: now())
        request(own.map { .joinOwn(room: $0) } ?? .join(code: code))
    }

    func toggle() {
        guard let room else { return }
        control(room.timeline.ratePpm > 0 ? .pause : .play)
    }

    func seek(to seconds: Double) {
        guard let room, let us = WatchPartyOutput.microseconds(seconds) else { return }
        control(.seek(item: room.media.item, us: us))
    }

    private func control(_ action: FerrexRemoteCoreFfi.Action) {
        guard let room else { return }
        guard canControl else { open(); return }
        request(.control(room: room.room, revision: room.revision, action: action))
    }

    func share() {
        guard let room, room.code != nil, !state.reconnecting else { return }
        request(.share(room: room.room, revision: room.revision, shared: !room.shared))
    }

    func transfer(_ roomID: String, revision: UInt64, member: String) {
        guard let room, room.room == roomID, room.code != nil, !state.reconnecting else { return }
        request(.transfer(room: roomID, revision: revision, member: member))
    }

    func end(_ roomID: String) {
        guard let room, room.room == roomID, room.code != nil, !state.reconnecting else { return }
        request(.end(room: roomID))
    }

    func resync() { output?.resync() }

    func leave() {
        if let room { request(.leave(room: room.room)) }
        dismiss()
    }

    /// Close, navigation and an ordinary Play replace this exact installation.
    func retire() {
        if state.joining || room != nil { step(.withdraw) }
        clear()
        showing = false
    }

    func reset() {
        output?.release(pause: true)
        clear()
        showing = false
        notice = nil
        unsupported = false
        ticker?.cancel()
        ticker = nil
        link.reset()
        client = PartyClientHandle(run: link.run)
        state = Self.empty
    }

    private func clear() {
        load?.cancel()
        load = nil
        pending = nil
        origin = nil
        resolving = false
        output?.release(pause: false)
        output = nil
        code = ""
        if let live = player?.owner as? LivePlaybackOwner {
            live.owner.routePlaybackCommand = nil
            live.owner.onPlaybackSafetyPause = nil
        }
    }

    private func failed() {
        if let room { request(.leave(room: room.room)) }
        clear()
        notice = "Couldn’t open this copy. Check your access and join again."
        showing = true
    }

    private func request(_ request: PartyRequest) {
        if case .report = request {} else { notice = nil }
        step(.request(request: request))
    }

    private func step(_ input: PartyInput) {
        let old = state
        let result = client.step(input: input, nowUs: now())
        state = result.view
        for frame in result.outgoing { link.send(frame) }
        if case .welcome = input {
            unsupported = !state.available
            if showing && state.available && room == nil && !state.joining { refresh() }
        }
        if result.effect == .pause {
            output?.release(pause: true)
            if state.reconnecting, origin != nil, output == nil {
                // A resolver result captured on the old connection must not
                // dismiss this sheet and launch while the seat is unconfirmed.
                load?.cancel()
                load = nil
                pending = nil
                resolving = true
                showing = true
            }
        }
        guard let room else {
            if old.current != nil {
                clear()
                showing = state.problem != nil
            }
            if !state.joining { origin = nil }
            return
        }
        guard !state.reconnecting else { return }
        if case .load? = result.effect {
            prepare(room)
        } else if old.reconnecting && output == nil && origin != nil {
            prepare(room)
        } else if old.current == nil {
            bind(room)
        } else if old.reconnecting || old.current?.revision != room.revision {
            output?.retarget(room.timeline)
        }
    }

    private func prepare(_ room: PartySnapshot) {
        guard let origin, player?.playbackGeneration == origin.generation, caller() == origin.caller else { failed(); return }
        resolving = true
        let media = room.media
        let item = ItemKey(kind: media.episode ? .episode : .movie, media: media.item, series: nil, library: nil)
        load?.cancel()
        load = Task { @MainActor [weak self, records] in
            let result = await records.record(for: item)
            guard !Task.isCancelled, let self, self.room?.room == room.room, !self.state.reconnecting else { return }
            guard let subject = Self.subject(result, media: media) else { self.failed(); return }
            self.pending = subject
            self.resolving = false
            // Finish dismissing the browser's sheet before presenting the player.
            self.showing = false
        }
    }

    private static func subject(_ result: DetailRecordLoad, media: PartyMedia) -> DetailPlaybackSubject? {
        guard case .loaded(let record, _) = result else { return nil }
        let value: DetailPlaybackSubject
        switch record {
        case .movie(let movie) where !media.episode:
            guard let file = movie.file else { return nil }
            value = DetailPlaybackSubject(media: movie.id, kind: .movie, library: movie.library, file: file)
        case .episode(let episode, _, _) where media.episode:
            guard let file = episode.file else { return nil }
            value = DetailPlaybackSubject(media: episode.id, kind: .episode, library: episode.library, file: file)
        default: return nil
        }
        guard DetailKey.canonical(value.media) == media.item, DetailKey.canonical(value.file.id) == media.file else { return nil }
        return value
    }

    func didDismiss() {
        guard let pending, let origin, let room, let player else { return }
        guard caller() == origin.caller, player.playbackGeneration == origin.generation,
              !state.reconnecting else { failed(); return }
        let time = link.estimate(now()).map { remoteTimelinePosition(timeline: room.timeline, serverUs: $0.serverUs) }
            ?? room.timeline.positionUs
        self.pending = nil
        self.origin = nil
        player.playInParty(DetailPlayRequest(target: .media(media: pending.media, progress: .absent),
                                             subject: pending, start: .at(seconds: Double(time) / 1_000_000),
                                             mpv: false, caller: origin.caller, title: room.media.title))
        guard self.room?.room == room.room else { return }
        bind(room)
    }

    private func bind(_ room: PartySnapshot) {
        guard let player, let current = WatchPartyOutput(player, media: room.media, now: now()) else { failed(); return }
        output = current
        code = ""
        current.retarget(room.timeline)
        guard let live = player.owner as? LivePlaybackOwner else { return }
        live.owner.routePlaybackCommand = { [weak self] command in
            guard let self, self.controlling else { return false }
            switch command {
            case .play: self.control(.play)
            case .pause: self.control(.pause)
            case .seek(let seconds): self.seek(to: seconds)
            }
            return true
        }
        // A call or lost audio output must not be undone by a follower tick.
        live.owner.onPlaybackSafetyPause = { [weak self] in self?.leave() }
    }

    private func startTicker() {
        guard ticker == nil else { return }
        ticker = Task { @MainActor [weak self] in
            while !Task.isCancelled, let delay = self?.tick() {
                try? await Task.sleep(for: delay)
            }
        }
    }

    @discardableResult
    func tick() -> Duration? {
        let time = now()
        let needed = showing || state.joining || room != nil
        link.pump(needed: needed)
        if !needed && !link.connected { ticker = nil; return nil }
        if state.joining && time >= lastTick + 250_000 {
            lastTick = time
            step(.tick)
        }
        if let origin, time >= origin.started + 45_000_000 { failed() }
        guard let room, let output, !state.reconnecting else { return .milliseconds(200) }
        if output.failed(time) { failed(); return .milliseconds(200) }
        if let health = output.advance(time, room: room, link: link) {
            request(.report(room: room.room, revision: room.revision, health: health))
        }
        return .milliseconds(25)
    }
}
