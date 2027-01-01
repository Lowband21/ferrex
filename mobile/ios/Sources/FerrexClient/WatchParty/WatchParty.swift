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
    private static let empty = PartyView(available: false, continuous: false, browsing: false,
                                         searching: false, choosing: false, page: nil,
                                         joining: false, reconnecting: false,
                                         current: nil, rooms: [], problem: nil)
    private(set) var state = WatchParty.empty
    private(set) var showing = false
    private(set) var devicesOpen = false
    private(set) var devices: [FerrexRemoteCoreFfi.Device] = []
    private(set) var you: DeviceKey?
    private var selected: DeviceKey?
    private var selectedPlayback: PlaybackSourceId? {
        didSet { reopeningSince = nil }
    }
    private var reopeningSince: UInt64?
    private var pendingScreen: (device: DeviceKey, room: String?, since: UInt64)?
    private var moveSession: PlaybackSourceId?
    private var rosterSources: [PlaybackChoice] = []
    @ObservationIgnored private var approvedOutput: (DeviceRoute, LocalOutput)?
    private(set) var moveDestination: DeviceKey?
    private(set) var replacement: Replacement?
    @ObservationIgnored private var routingGeneration: Int?
    private(set) var notice: String?
    let restart = RestartNotice()
    private(set) var resolving = false
    private(set) var unsupported = false
    private(set) var code = ""
    enum Panel: Equatable {
        case people, queue, find, results
        case choice(PartyResult)
    }
    var panel: Panel = .people
    struct PlaylistDecision {
        let id = UUID()
        let room: String
        let occurrence: String
        let revision: UInt64
        let question: String
        let command: PartyRequest
    }
    private(set) var playlistDecision: PlaylistDecision?

    func cancelTrackChange() { playlistDecision = nil }

    func confirmTrackChange(_ id: UUID) {
        guard let change = playlistDecision, change.id == id else { return }
        playlistDecision = nil
        guard let room, change.room == room.room, change.revision == room.revision,
              change.occurrence == room.programme?.occurrence, directsPlaylist, canControl else {
            notice = "Playback changed. Select the track again."
            return
        }
        panel = .people
        request(change.command)
    }

    func requestTrack(_ result: PartyResult, from page: PartyPage) {
        guard playlistDecision == nil, let room, let live = room.programme?.live, let playlist = live.playlist,
              let occurrence = room.programme?.occurrence, canControl, directsPlaylist,
              case .queued(let entry) = result.choice, playlist.entry != entry, !state.searching,
              case .playlist(let channel, let requested) = page.catalog,
              channel == live.channel, requested == occurrence, page == state.page, page.results.contains(result)
        else { return }
        playlistDecision = PlaylistDecision(room: room.room, occurrence: occurrence, revision: room.revision,
            question: "Play “\(result.title)” for everyone?",
            command: .playlistPick(room: room.room, occurrence: occurrence, revision: room.revision, entry: entry))
    }
    var query = ""
    @ObservationIgnored private var reopenRoom = false
    @ObservationIgnored private var replacing = false
    @ObservationIgnored private var awaitingDismissal = false

    private struct AdmissionOutput {
        let previous: LocalOutput?
    }

    private struct Origin {
        let generation: Int
        let caller: CallerToken
        let started: UInt64
        var admission: AdmissionOutput? = nil
    }
    private struct Tune {
        let id = UUID()
        let channel: String
        let music: Bool
        let local: @MainActor (Bool) -> Bool
    }
    private var tuning: Tune?
    @ObservationIgnored private weak var player: PlayerController?
    @ObservationIgnored weak var catalogStore: BrowseStore?
    weak var catalog: CatalogPlayer?
    @ObservationIgnored private var pendingCatalog = false
    @ObservationIgnored private let records: any DetailRecordSource
    @ObservationIgnored private let caller: @MainActor () -> CallerToken?
    @ObservationIgnored private let now: @MainActor () -> UInt64
    @ObservationIgnored private let link: WatchPartyLink
    @ObservationIgnored private var client: PartyClientHandle
    @ObservationIgnored private var output: WatchPartyOutput?
    // Decoder settlement and clock acquisition can happen after the last
    // paused position notification. Publish only changes in readiness.
    private var storyReady = false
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
        link.roster = { [weak self] you, devices in
            self?.receivedDevices(you, devices)
        }
        link.moveStatus = { [weak self] destination, status in self?.moved(destination, status: status) }
        link.server = { [weak self] server in
            guard let self else { return }
            switch server {
            case .restarting: restart.begun()
            case .answered(let boot): answered(boot)
            }
        }
    }

    var room: PartySnapshot? { state.current }
    var playingHere: Bool { player?.presented == true || catalog != nil }
    var controlling: Bool { room != nil && output?.current == true }
    /// All observations still come from this device's ordinary decoder.
    /// The server clock is used only to schedule a separately approved reel.
    var storyRoom: StoryRoom? {
        guard let room, state.available, !state.browsing, !state.reconnecting, !checking,
              let output, output.current, let player, let source = player.partySource,
              source.partyTarget == room.media?.partyTarget, link.connected,
              pending == nil, origin == nil, !replacing, moveDestination == nil else { return nil }
        return StoryRoom.snapshot(room, paused: player.owner.phase == .paused && !showing && storyReady)
    }

    func storyTime(_ expected: StoryRoom) -> UInt64? {
        guard expected.ready, expected == storyRoom else { return nil }
        // The Rust party client accepts only timelines on this link's boot.
        return link.estimate(now())?.serverUs
    }

    var canHost: Bool {
        if let catalog { return catalog.partyReady && catalog.partyTarget != nil }
        guard let player, !player.story.showing, player.partySource != nil, player.engine != nil else { return false }
        return player.status == .playing || player.status == .paused
    }
    var directsPlaylist: Bool {
        guard let room, room.programme?.live?.playlist != nil else { return false }
        return room.shared || room.members.contains { $0.yours && $0.host }
    }

    var canControl: Bool {
        guard let room, room.media != nil, !state.reconnecting else { return false }
        return room.code != nil || ((room.shared || directsPlaylist) && !room.waiting)
    }
    var checkingChannel: Bool { tuning?.music == false }

    var connectingMusic: (id: UUID, label: String)? {
        guard let tuning, tuning.music, state.joining else { return nil }
        return (tuning.id, adoptingQueue == nil ? "Joining playlist…" : "Connecting queue to Devices…")
    }

    var usesPlayerSheet: Bool {
        if player?.presented == true { return true }
        if let playing = catalogStore?.listening?.screen.playback,
           playing.watchParty === self || playing.queueParty === self {
            return catalogStore?.showingMusic == true
        }
        return playingHere
    }

    var panelTitle: String {
        room?.programme?.live?.playlist != nil || connectingMusic != nil ? "Group listening" : "Watch party"
    }

    func cancelMusicCheck(_ id: UUID) {
        if connectingMusic?.id == id { retire() }
    }

    func cancelChannelCheck() {
        if checkingChannel { retire() }
    }
    var checking: Bool {
        if state.joining || resolving || tuning != nil { return true }
        // Reserve this output from the tap through admission. A catalog or
        // channel start in that gap could otherwise collide with a join.
        guard let route = state.routing, let you else { return false }
        return route.to == you || route.from == you
    }

    func openDevices() {
        devicesOpen = true
        showing = true
        notice = nil
        code = ""
        panel = .people
        startTicker()
    }

    func open() {
        devicesOpen = false
        showing = true
        notice = nil
        startTicker()
        if room == nil && !checking && state.available { refresh() }
    }

    func dismiss() {
        playlistDecision = nil
        cancelReplacement()
        if room == nil && state.joining && state.routing == nil { retire() }
        if resolving || (state.joining && state.browsing && !state.reconnecting) { cancelLoad() }
        showing = false
        panel = .people
        code = ""
    }

    func playerDismissed() {
        guard reopenRoom else { return }
        reopenRoom = false
        if room != nil && state.browsing && !playingHere { showing = true }
    }

    /// Detail Play opens an explicit group choice. Guests can contribute
    /// without disconnecting from the room or commandeering other screens.
    func offer(_ request: DetailPlayRequest) -> Bool {
        guard hasQueue else { return false }
        guard caller() == request.caller, !checking else { return true }
        let subject = request.subject
        open()
        guard let item = DetailKey.canonical(subject.media), let file = DetailKey.canonical(subject.file.id) else {
            notice = "This title isn’t available to the party."
            return true
        }
        let target = PartyTarget(item: item, file: file, episode: subject.kind == .episode)
        panel = .choice(PartyResult(choice: .item(target: target), title: request.title))
        return true
    }

    func offerChannel(_ id: String, revision: UInt64, title: String) {
        guard hasQueue, !checking, let channel = DetailKey.canonical(id) else { return }
        open()
        panel = .choice(PartyResult(choice: .channel(channel: channel, revision: revision), title: title))
    }

    @ObservationIgnored private var listeningOptions: (station: String, kbps: UInt16?, leveling: Int)?

    @ObservationIgnored private var adoptingQueue: (station: String, playing: Bool)?

    func playQueue(_ source: CatalogPlayer, kbps: UInt16?, leveling: Int) -> Bool {
        guard let token = caller(), let player, !checking, room == nil,
              catalogStore?.listening?.screen.playback === source, let station = source.deviceStation,
              let position = WatchPartyOutput.microseconds(source.seconds) else { return false }
        origin = Origin(generation: player.playbackGeneration, caller: token, started: now())
        listeningOptions = (station, kbps, leveling)
        adoptingQueue = (station, source.playing)
        tuning = Tune(channel: station, music: true, local: { _ in false })
        startTicker()
        request(.playQueue(station: station, positionUs: position, playing: source.playing))
        return state.joining
    }

    func tunePlaylist(_ id: String, kbps: UInt16?, leveling: Int) -> Bool {
        guard let token = caller(), !checking else { return false }
        if room?.programme?.live?.channel == id, room?.programme?.live?.playlist != nil {
            if state.browsing { watch() } else { catalogStore?.showingMusic = true }
            return true
        }
        guard tune(id, alone: false, from: token, music: true, local: { _ in false }) else { return false }
        listeningOptions = (id, kbps, leveling)
        return true
    }

    func tune(_ id: String, alone: Bool, from token: CallerToken, music: Bool = false, local: @escaping @MainActor (Bool) -> Bool) -> Bool {
        guard let player, !checking, room == nil, caller() == token, let channel = DetailKey.canonical(id) else { return false }
        tuning = Tune(channel: channel, music: music, local: local)
        origin = Origin(generation: player.playbackGeneration, caller: token, started: now())
        notice = nil
        startTicker()
        request(.watchChannel(channel: channel, alone: alone))
        return true
    }

    private func startLocal(_ tune: Tune, idle: Bool) {
        let source = origin
        tuning = nil
        origin = nil
        guard let source, source.caller == caller(), player?.playbackGeneration == source.generation else {
            step(.cancelChannelStart)
            return
        }
        // The guide owns any move confirmation for this exact selection.
        if !tune.local(idle) { step(.cancelChannelStart) }
    }

    func channelStep(previous: Bool) {
        navigate(previous ? .previous : .next)
    }

    func nextTurn() {
        navigate(.nextTurn)
    }

    private func navigate(_ step: LiveNavigation) {
        guard let room, !state.reconnecting, let command = liveChannelCommand(room: room, step: step) else { return }
        guard room.programme?.live?.playlist != nil else { request(command); return }
        guard let occurrence = room.programme?.occurrence, playlistDecision == nil, canControl else { return }
        open()
        catalogStore?.showingMusic = true
        playlistDecision = PlaylistDecision(room: room.room, occurrence: occurrence, revision: room.revision,
            question: step == .previous ? "Play the previous track for everyone?" : "Play the next track for everyone?",
            command: command)
    }

    var hasQueue: Bool {
        guard let programme = room?.programme else { return false }
        return programme.live == nil
    }

    func back() {
        if playlistDecision != nil { playlistDecision = nil; return }
        guard hasQueue else { panel = .people; return }
        switch panel {
        case .choice(let value) where state.page?.results.contains(value) == true: panel = .results
        case .results:
            if case .titles? = state.page?.catalog { panel = .find }
            else if case .episodes? = state.page?.catalog { find(.titles(query: query)) }
            else { panel = .queue }
        default: panel = .queue
        }
    }

    func find(_ catalog: PartyCatalog, offset: UInt32 = 0) {
        guard let room, !state.reconnecting, !state.searching else { return }
        if case .playlist(let channel, let occurrence) = catalog {
            guard room.programme?.live?.playlist != nil, room.programme?.live?.channel == channel,
                  room.programme?.occurrence == occurrence else { return }
        } else if !hasQueue { return }
        panel = .results
        request(.find(room: room.room, catalog: catalog, offset: offset))
    }

    func choose(_ choice: PartyChoice, play: Bool) {
        guard let room, hasQueue, !state.reconnecting, !state.choosing, !play || room.code != nil else { return }
        request(.choose(room: room.room, revision: room.revision, choice: choice, play: play))
    }

    func editEntry(_ entry: String, revision: UInt64, _ change: PartyEdit) {
        guard let room, room.code != nil, !state.reconnecting else { return }
        panel = .queue
        request(.edit(room: room.room, queueRevision: revision, entry: entry, change: change))
    }

    var canStopForEveryone: Bool {
        guard let room, let programme = room.programme, room.media != nil, !state.reconnecting else { return false }
        return room.code != nil || (programme.live != nil && (room.shared || directsPlaylist))
    }

    func stopForEveryone() {
        guard let room, canStopForEveryone else { return }
        request(.stop(room: room.room, revision: room.revision))
    }

    func watch() { step(.watch) }

    func edit(_ value: String) {
        code = String(value.uppercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.prefix(6))
        notice = nil
    }

    func refresh() { request(.discover) }

    func start() {
        if let catalog, canHost, let target = catalog.partyTarget, let us = WatchPartyOutput.microseconds(catalog.seconds) {
            request(.create(target: target, positionUs: us, shared: true))
            return
        }
        if state.continuous && !playingHere {
            request(.open(shared: true))
            return
        }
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

    func detachVideo(_ video: CatalogPlayer) {
        guard catalog === video else { return }
        if controlling && !replacing { browse(finished: video.ended) }
        catalog = nil
    }

    func setPlaying(_ playing: Bool) { control(playing ? .play : .pause) }

    func toggle() {
        guard let room else { return }
        control(room.timeline.ratePpm > 0 ? .pause : .play)
    }

    func seek(to seconds: Double) {
        guard let media = room?.media, let us = WatchPartyOutput.microseconds(seconds) else { return }
        control(.seek(item: media.item, us: us))
    }

    /// During a stall the local frame can be far behind the room. A relative
    /// skip should move everyone from the shared playhead, even before this
    /// installation's first observed frame.
    func skip(by delta: Double) {
        guard let room, let media = room.media, delta.isFinite else { return }
        guard let clock = link.estimate(now()) else { open(); return }
        let us = remoteTimelinePosition(timeline: room.timeline, serverUs: clock.serverUs)
        let target = max(0, Double(us) / 1_000_000 + delta)
        seek(to: media.durationUs.map { min(target, Double($0) / 1_000_000) } ?? target)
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

    /// Back releases just this renderer. EOF can only finish an occurrence
    /// that is still bound to the current native installation.
    func browse(finished: Bool = false) {
        guard room?.programme != nil else { retire(); return }
        let ended = finished && controlling
        releasePlayer()
        step(ended ? .finished : .browse)
        showing = false
        panel = .people
    }

    private func closeCurrentPlayback() {
        if let catalog {
            Task { @MainActor [weak catalog] in _ = await catalog?.closePartyVideo() }
        } else { player?.closePlayback() }
    }

    private func cancelLoad() {
        let close = replacing
        browse()
        if close { closeCurrentPlayback() }
    }

    /// Single-title rooms still withdraw when the player closes.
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
        devicesOpen = false
        devices = []
        you = nil
        selected = nil
        selectedPlayback = nil
        pendingScreen = nil
        rosterSources = []
        approvedOutput = nil
        moveSession = nil
        moveDestination = nil
        replacement = nil
        routingGeneration = nil
        link.reset()
        client = PartyClientHandle(run: link.run)
        state = Self.empty
        restart.forget()
    }

    /// The run of the server, from the party's own link or any other answer.
    func answered(_ boot: String) { restart.answered(boot, together: room != nil) }

    private func clear() {
        listeningOptions = nil
        adoptingQueue = nil
        tuning = nil
        let close = replacing
        releasePlayer()
        if close { closeCurrentPlayback() }
        panel = .people
        query = ""
        reopenRoom = false
    }

    private func releasePlayer() {
        replacing = false
        awaitingDismissal = false
        load?.cancel()
        load = nil
        pending = nil
        pendingCatalog = false
        origin = nil
        resolving = false
        output?.release(pause: false)
        output = nil
        storyReady = false
        code = ""
        if let live = player?.owner as? LivePlaybackOwner {
            live.owner.routePlaybackCommand = nil
            live.owner.onPlaybackSafetyPause = nil
        }
    }

    private func failed() {
        if room?.programme != nil {
            let close = replacing || controlling
            browse()
            notice = "Couldn’t open this copy. Check access and return to playback to try again."
            if close {
                reopenRoom = true
                closeCurrentPlayback()
            } else { showing = true }
        } else {
            if let room { request(.leave(room: room.room)) }
            clear()
            notice = "Couldn’t open this copy. Check your access and join again."
            showing = true
        }
    }

    private func request(_ request: PartyRequest) {
        if case .report = request {} else { notice = nil }
        step(.request(request: request))
    }

    private func step(_ input: PartyInput) {
        let old = state
        if case .received(.prepareDevice(let prompt)) = input {
            prepareDevice(prompt)
            return
        }
        if case .welcome = input { _ = client.step(input: .place(start: place()), nowUs: now()) }
        let result = client.step(input: input, nowUs: now())
        state = result.view
        if let outcome = result.restart {
            restart.party(outcome, music: old.current?.programme?.live?.playlist != nil)
        } else if old.reconnecting && !state.reconnecting {
            restart.settled()
        }
        if let device = result.selectedDevice {
            followArrival(device, room: result.selectedRoom)
        }
        if state.routing == nil { approvedOutput = nil }
        for frame in result.outgoing { link.send(frame) }
        if case .welcome = input {
            unsupported = !state.available
            if showing && !devicesOpen && state.available && room == nil && !state.joining { refresh() }
        }
        if let tuning, !state.joining {
            if result.localChannel == tuning.channel {
                startLocal(tuning, idle: result.idleChannel)
                if tuning.music {
                    notice = "Update the server to use group listening. Choose Play on my own to listen here."
                    showing = true
                }
                return
            }
            if old.joining || state.problem != nil {
                self.tuning = nil
                if let live = room?.programme?.live, (live.playlist != nil) != tuning.music {
                    retire()
                    notice = "Playback changed. Open the list again before joining."
                    showing = true
                    return
                }
                guard room?.programme?.live?.channel == tuning.channel else {
                    let queue = adoptingQueue != nil
                    adoptingQueue = nil
                    origin = nil
                    if tuning.music && state.problem == .noProgramme {
                        notice = "This playlist has no available tracks."
                    } else if state.problem == nil || state.problem == .unavailable {
                        if queue {
                            notice = "Couldn’t connect this queue to Devices. Check your connection and Sync Play permissions."
                        } else if tuning.music {
                            notice = "Couldn’t join the playlist. Check your connection, library access and Sync Play permissions."
                        } else {
                            notice = "Couldn’t join the channel. Check your connection and access, then try again."
                        }
                    } else { notice = nil }
                    showing = true
                    return
                }
            }
        }
        if old.current?.programme?.occurrence != room?.programme?.occurrence || state.reconnecting {
            playlistDecision = nil
        }
        if let live = room?.programme?.live {
            if live.playlist == nil || old.current?.programme?.occurrence != room?.programme?.occurrence {
                if panel != .people { panel = .people }
            }
        } else if old.choosing && !state.choosing && state.problem == nil && hasQueue {
            panel = .queue
        }
        if state.reconnecting && !old.reconnecting {
            output?.release(pause: result.effect == .pause, reconnecting: true)
            if origin != nil, output == nil {
                // A resolver result captured on the old connection must not
                // dismiss this sheet and launch while the seat is unconfirmed.
                load?.cancel()
                load = nil
                pending = nil
                resolving = true
                showing = true
            }
        } else if result.effect == .pause {
            output?.release(pause: true)
        }
        guard let room else {
            if old.current != nil {
                let stop = result.effect == .stop && output?.current == true
                let keepPicker = devicesOpen && showing && !stop
                clear()
                showing = keepPicker || state.problem != nil
                if stop { closeCurrentPlayback() }
            }
            if !state.joining && tuning == nil { origin = nil }
            return
        }
        guard !state.reconnecting else { return }
        if room.media == nil {
            guard old.current?.media != nil || old.current == nil else { return }
            let close = controlling || replacing || (origin?.generation == player?.playbackGeneration && playingHere)
            releasePlayer()
            if close {
                reopenRoom = true
                showing = false
                closeCurrentPlayback()
            } else { showing = true }
            if panel != .queue { panel = .people }
            return
        }
        if case .load? = result.effect {
            if old.current != nil {
                // Even the same file played twice has a fresh occurrence.
                // Invalidate old callbacks before resolving the new file.
                let replace = controlling || replacing
                releasePlayer()
                if replace, let media = room.media {
                    replacing = true
                    if let catalog { catalog.pause() }
                    else { player?.switchingPartyTitle(media.title) }
                }
                guard let player, let caller = caller() else { failed(); return }
                origin = Origin(generation: player.playbackGeneration, caller: caller, started: now())
            }
            prepare(room)
        } else if old.reconnecting && output == nil && origin != nil && !state.browsing {
            prepare(room)
        } else if old.current == nil {
            bind(room)
        } else if old.reconnecting || old.current?.revision != room.revision {
            output?.retarget(room.timeline)
        }
    }

    private func prepare(_ room: PartySnapshot) {
        guard let media = room.media, let origin, player?.playbackGeneration == origin.generation,
              caller() == origin.caller else { failed(); return }
        reopenRoom = false
        resolving = true
        let item = ItemKey(kind: media.episode ? .episode : .movie, media: media.item, series: nil, library: nil)
        load?.cancel()
        load = Task { @MainActor [weak self, records] in
            let result: DetailRecordLoad? = if room.programme?.live?.playlist != nil {
                nil
            } else { await records.record(for: item) }
            guard !Task.isCancelled, let self, self.room?.room == room.room, !self.state.reconnecting,
                  self.room?.programme?.occurrence == room.programme?.occurrence, !self.state.browsing else { return }
            guard self.caller() == origin.caller, self.player?.playbackGeneration == origin.generation,
                  self.stillApproved(origin) else { self.failed(); return }
            if let result, let subject = Self.subject(result, media: media) {
                if let previous = origin.admission?.previous?.listening {
                    guard let store = self.catalogStore, let browser = store.listening,
                          let other = browser.screen.playback, other.playbackInstance == previous,
                          await other.finish(), !Task.isCancelled, self.caller() == origin.caller,
                          self.room?.media == media, self.room?.programme?.occurrence == room.programme?.occurrence,
                          !self.state.browsing, !self.state.reconnecting, self.stillApproved(origin),
                          store.listening === browser, browser.screen.playback === other else {
                        if !Task.isCancelled { self.failed() }
                        return
                    }
                    store.stopListening(browser)
                } else if let catalog = self.catalog {
                    guard await catalog.closePartyVideo(), !Task.isCancelled, self.room?.media == media,
                          self.room?.programme?.occurrence == room.programme?.occurrence, !self.state.browsing else {
                        if !Task.isCancelled { self.failed() }
                        return
                    }
                }
                if origin.admission != nil {
                    self.origin?.admission = AdmissionOutput(previous: self.installed)
                }
                self.pending = subject
                self.pendingCatalog = false
            } else if let key = UUID(uuidString: media.file), key.uuid.6 >> 4 == 5, self.catalogStore != nil {
                if let player = self.player, player.presented {
                    player.closePlayback()
                    guard let caller = self.caller() else { self.failed(); return }
                    self.origin = Origin(generation: player.playbackGeneration, caller: caller, started: self.now(),
                        admission: origin.admission.map { _ in AdmissionOutput(previous: self.installed) })
                }
                self.pendingCatalog = true
                self.pending = nil
            } else { self.failed(); return }
            self.resolving = false
            if self.showing {
                // A browser sheet has to finish dismissing before the cover.
                self.awaitingDismissal = true
                self.showing = false
            } else { self.launchPending() }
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
        guard awaitingDismissal else { return }
        awaitingDismissal = false
        launchPending()
    }

    private func launchCatalog() {
        guard let origin, let room, let media = room.media, let store = catalogStore,
              let session = store.features?.session, let browser = store.features?.libraryBrowser(permitted: { [weak store] in
                  store?.authority == session.scope.authority && store?.catalogPlayer?.presented != true
              }) else { failed(); return }
        if let live = room.programme?.live, live.playlist != nil, let listeningOptions,
           listeningOptions.station == live.channel {
            browser.audioKbps = listeningOptions.kbps
            browser.leveling = listeningOptions.leveling
        }
        pendingCatalog = false
        resolving = true
        load = Task { @MainActor [weak self] in
            let joining: @MainActor () -> Bool = { [weak self] in
                guard let self else { return false }
                return !Task.isCancelled && self.caller() == origin.caller && self.origin?.started == origin.started &&
                    self.player?.playbackGeneration == origin.generation && self.room?.room == room.room &&
                    self.room?.media == media && self.room?.programme?.occurrence == room.programme?.occurrence &&
                    !self.state.browsing && !self.state.reconnecting
            }
            guard let self, joining() else { return }
            guard self.stillApproved(origin) else { self.failed(); return }
            do {
                if let selection = self.adoptingQueue {
                    guard selection.station == room.programme?.live?.channel,
                          room.programme?.live?.playlist?.personalQueue == true,
                          let source = store.listening?.screen.playback,
                          source.deviceStation == selection.station, source.playing == selection.playing,
                          let observed = WatchPartyOutput.microseconds(source.seconds),
                          remoteQueueStartMatches(acceptedUs: room.timeline.positionUs, observedUs: observed,
                                                  playing: selection.playing) else {
                        self.retire()
                        self.notice = "The queue changed while connecting. Try Devices again from the current track."
                        self.showing = true
                        return
                    }
                }
                if let current = self.catalog {
                    guard await current.closePartyVideo(), joining() else { throw NativeRequestError.stale }
                } else if let other = store.listening?.screen.playback {
                    guard await other.finish(), joining(), self.stillApproved(origin),
                          other === store.listening?.screen.playback
                        else { throw NativeRequestError.stale }
                    store.stopListening()
                }
                try await browser.enterParty(store, target: media.partyTarget, programme: room.programme, position: {
                    let clock = self.room?.timeline ?? room.timeline
                    let us = self.link.estimate(self.now()).map { remoteTimelinePosition(timeline: clock, serverUs: $0.serverUs) }
                        ?? clock.positionUs
                    return us / 1_000
                }, currentRequest: joining)
                guard joining(), let latest = self.room else { store.stopListening(browser); return }
                self.resolving = false
                self.origin = nil
                self.replacing = false
                self.panel = .people
                self.bind(latest)
                if let selection = self.adoptingQueue, selection.station == latest.programme?.live?.channel, self.controlling {
                    self.adoptingQueue = nil
                    self.openDevices()
                }
            } catch {
                browser.close()
                if joining() { self.failed() }
            }
        }
    }

    private func launchPending() {
        if pendingCatalog { launchCatalog(); return }
        guard let pending, let origin, let room, let media = room.media, let player, !state.browsing else { return }
        guard caller() == origin.caller, player.playbackGeneration == origin.generation,
              !state.reconnecting, stillApproved(origin) else { failed(); return }
        let time = link.estimate(now()).map { remoteTimelinePosition(timeline: room.timeline, serverUs: $0.serverUs) }
            ?? room.timeline.positionUs
        self.pending = nil
        self.origin = nil
        replacing = false
        panel = .people
        player.playInParty(DetailPlayRequest(target: .media(media: pending.media, progress: .absent),
                                             subject: pending, start: .at(seconds: Double(time) / 1_000_000),
                                             mpv: false, caller: origin.caller, title: media.title))
        guard self.room?.room == room.room, !state.browsing else { return }
        bind(room)
    }

    private func bind(_ room: PartySnapshot) {
        guard let player, let media = room.media, let current = WatchPartyOutput(player, media: media, now: now()) else {
            failed()
            return
        }
        output = current
        storyReady = false
        code = ""
        current.retarget(room.timeline)
        if catalog != nil { return }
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
        live.owner.onPlaybackSafetyPause = { [weak self] in
            guard let self else { return }
            if self.room?.programme != nil {
                self.browse()
                self.closeCurrentPlayback()
            } else { self.leave() }
        }
    }

    private func startTicker() {
        guard ticker == nil else { return }
        ticker = Task { @MainActor [weak self] in
            while !Task.isCancelled, let delay = self?.tick() {
                try? await Task.sleep(for: delay)
            }
        }
    }

    private func publishChannel() {
        guard state.channels else { return }
        guard let player, let session = player.channel, !session.done else {
            if state.publishing != nil { step(.publishChannel(output: nil)) }
            return
        }
        guard let source = player.channelSource, let launch = session.rendererID,
              let channel = session.view?.session.channelId, let seconds = player.position?.seconds,
              let us = WatchPartyOutput.microseconds(seconds) else { return }
        let sample = ChannelOutput(channel: channel, launch: launch,
                                   target: source.partyTarget, positionUs: us, playing: player.status == .playing)
        step(.publishChannel(output: sample))
    }

    @discardableResult
    func tick() -> Duration? {
        let time = now()
        if let start = reopeningSince, time &- start >= 4_000_000 {
            selected = nil
            selectedPlayback = nil
        }
        if let origin, tuning != nil, (origin.caller != caller() || player?.playbackGeneration != origin.generation) {
            retire()
        }
        publishChannel()
        let needed = showing || tuning != nil || player?.channel != nil || state.publishing != nil || state.joining || room != nil || state.routing != nil || moveDestination != nil
        link.pump(needed: needed)
        if !needed && !link.connected { ticker = nil; return nil }
        if (state.joining || state.searching || state.choosing || state.routing != nil) && time >= lastTick + 250_000 {
            lastTick = time
            step(.tick)
        }
        if let origin, time >= origin.started + (tuning != nil ? 65_000_000 : 45_000_000) { failed() }
        guard let room, let output, !state.reconnecting else {
            if storyReady { storyReady = false }
            return .milliseconds(200)
        }
        if output.failed(time) { failed(); return .milliseconds(200) }
        if let health = output.advance(time, room: room, link: link) {
            request(.report(room: room.room, revision: room.revision, health: health))
        }
        let ready = room.timeline.ratePpm == 0 && output.settled && link.estimate(time) != nil
        if ready != storyReady { storyReady = ready }
        return .milliseconds(25)
    }
}

// MARK: - Playback devices

extension WatchParty {
    /// Standalone iOS playback is private to the admitting client. Bind a
    /// replacement to the exact player(s) seen when the action was offered.
    struct LocalOutput: Equatable {
        let generation: Int?
        let target: PartyTarget?
        let catalog: UUID?
        let listening: UUID?
    }

    private var installed: LocalOutput? {
        let listening = catalogStore?.listening?.screen.playback
        guard playingHere || listening != nil else { return nil }
        // The same player object is reused between gapless occurrences.
        return LocalOutput(generation: player?.playbackGeneration,
            target: catalog?.partyTarget ?? player?.partySource?.partyTarget,
            catalog: catalog?.playbackInstance, listening: listening?.playbackInstance)
    }

    private var localOutput: LocalOutput? { room == nil ? installed : nil }

    private func stillApproved(_ origin: Origin) -> Bool {
        guard let admission = origin.admission else { return true }
        return admission.previous == installed
    }

    private var reservingOutput: Bool {
        guard let permit = approvedOutput, let route = state.routing else { return false }
        return permit.0 == route && route.to == you && localOutput == permit.1
    }

    struct Screen: Identifiable {
        let device: FerrexRemoteCoreFfi.Device
        let actions: DeviceControls
        let source: DeviceKey?
        let session: DeviceSession?
        let generation: Int?
        let local: LocalOutput?
        var id: String { device.key.clientDeviceId }
        var name: String { device.displayName ?? device.state.name }
        var section: Int {
            if device.presence == .offline { return 3 }
            if actions.active { return 0 }
            if actions.add != nil || actions.moveGroup != nil || actions.transfer != nil { return 1 }
            if device.presence == .online, device.caps.video, device.routing?.group == nil,
               device.state.acceptsRemoteStart, device.state.session?.controlOnly != true,
               device.state.session?.rendering != .loading { return 1 }
            return 2
        }
    }

    struct Replacement {
        let screen: Screen
        let expected: DeviceSession?
        let route: DeviceRoute?
        var action: String { route?.action == .add ? "Replace and add" : "Replace and move" }
    }

    var busy: Bool { checking || state.routing != nil || state.reconnecting || moveDestination != nil }
    var localTitle: String? { catalog != nil ? "Library video" : (playingHere ? player?.title : nil) }

    struct PlaybackOption: Identifiable {
        let key: PlaybackSourceId?
        let source: DeviceKey
        let devices: [DeviceKey]
        let label: String
        var id: String { source.clientDeviceId }
    }

    var options: [PlaybackOption] {
        guard let you else { return [] }
        var values = rosterSources.map {
            PlaybackOption(key: $0.id, source: $0.source, devices: $0.devices, label: $0.name)
        }
        // This client keeps standalone playback private. Keep a route back
        // to the local controls without announcing the item to the hub.
        if localOutput != nil, !values.contains(where: { $0.devices.contains(you) }),
           devices.contains(where: { $0.key == you && $0.presence == .online }) {
            values.insert(PlaybackOption(key: nil, source: you, devices: [you], label: "This device"), at: 0)
        }
        return values
    }

    private func receivedDevices(_ identity: DeviceKey?, _ updates: [FerrexRemoteCoreFfi.Device]) {
        if you != identity {
            selected = nil
            selectedPlayback = nil
            pendingScreen = nil
        }
        you = identity
        devices = updates.filter { $0.key.accountId == identity?.accountId }
        rosterSources = identity.map { playbackSources(you: $0, devices: devices) } ?? []
        if let arrival = pendingScreen,
           (now() &- arrival.since) >= 4_000_000 || selectGroup(arrival.device, room: arrival.room) {
            pendingScreen = nil
        }
        if let key = selectedPlayback, !rosterSources.contains(where: { $0.id == key }) {
            // A mixed queue may briefly close one decoder before opening
            // another. A different session on the same screen is distinct.
            if case .session = key, let selected,
               devices.contains(where: { $0.key == selected && $0.presence != .offline }),
               !rosterSources.contains(where: { $0.devices.contains(selected) }) {
                let start = reopeningSince ?? now()
                if now() &- start < 4_000_000 {
                    reopeningSince = start
                    return
                }
            }
            selected = nil
            selectedPlayback = nil
        } else {
            reopeningSince = nil
        }
    }

    @discardableResult
    private func selectGroup(_ device: DeviceKey, room: String?) -> Bool {
        guard let group = devices.first(where: { $0.key == device && $0.presence == .online })?.routing?.group,
              room == nil || room == group.room,
              let choice = rosterSources.first(where: { $0.devices.contains(device) }) else { return false }
        selected = device
        selectedPlayback = choice.id
        return true
    }

    private func followArrival(_ device: DeviceKey, room: String? = nil) {
        guard device.accountId == you?.accountId else { return }
        // An acknowledgement can precede the roster change. Never pin the
        // previous solo player that happened to occupy the destination.
        pendingScreen = selectGroup(device, room: room) ? nil : (device, room, now())
    }

    func choosePlayback(_ choice: PlaybackOption) {
        guard !busy, replacement == nil, options.contains(where: {
            $0.key == choice.key && $0.devices.contains(choice.source)
        }) else { return }
        pendingScreen = nil
        selected = choice.source
        selectedPlayback = choice.key
        notice = nil
    }

    var source: FerrexRemoteCoreFfi.Device? {
        guard let you else { return nil }
        if reopeningSince != nil { return nil }
        if let chosen = selectedPlayback, let match = rosterSources.first(where: { $0.id == chosen }) {
            return devices.first { $0.key == selected && $0.presence == .online && match.devices.contains($0.key) }
                ?? devices.first { $0.key == match.source }
        }
        if let room {
            return devices.first { $0.key == you && $0.routing?.group?.room == room.room }
        }
        if localOutput != nil {
            return devices.first { $0.key == you && $0.routing?.group == nil }
        }
        guard let choice = rosterSources.first else { return nil }
        return devices.first { $0.key == choice.source }
    }

    func canDirect(_ screen: Screen) -> Bool {
        let device = screen.device
        guard device.key == screen.source, device.presence == .online else { return false }
        if let group = device.routing?.group {
            return group.room != room?.room && playbackGroupControl(device: device, action: .play) != nil
        }
        guard let session = device.state.session else { return false }
        return session.role == .leader && session.rendering != .loading
    }

    /// Selection is passive. A transport press must still point at the
    /// same group occurrence and revision, or the same standalone owner.
    func direct(_ screen: Screen, offset: Int? = nil) {
        guard !busy, let live = current(screen), canDirect(live) else { return }
        let device = live.device
        func position(_ timeline: PlaybackTimeline, _ duration: UInt64?) -> UInt64? {
            guard let offset, let duration, let server = link.estimate(now()) else { return nil }
            let us = min(duration, remoteTimelinePosition(timeline: timeline, serverUs: server.serverUs))
            let delta = UInt64(offset.magnitude) * 1_000_000
            if offset < 0 { return us > delta ? us - delta : 0 }
            return us + min(delta, duration - us)
        }
        if let group = device.routing?.group {
            guard let clock = group.transport, let shown = screen.device.routing?.group,
                  shown.room == group.room, shown.member == group.member, shown.occurrence == group.occurrence,
                  shown.transport?.revision == clock.revision else { return }
            let action: GroupAction
            if offset != nil {
                guard let us = position(clock.timeline, clock.durationUs) else { return }
                action = .seek(us: us)
            } else { action = shown.playing ? .pause : .play }
            if let command = playbackGroupControl(device: device, action: action) { request(command) }
        } else if let session = device.state.session, screen.device.routing?.group == nil,
                  let shown = screen.device.state.session, shown.deviceIdentity == session.deviceIdentity {
            let action: FerrexRemoteCoreFfi.Action
            if offset != nil {
                guard let us = position(session.timeline, session.durationUs) else { return }
                action = .seek(item: session.item.id, us: us)
            } else { action = shown.rendering == .playing ? .pause : .play }
            link.control(session.id, action: action)
        }
    }

    var screens: [Screen] {
        guard let you else { return [] }
        let from = source
        let local = room == nil && playingHere && canHost && from?.key == you
        var rows: [Screen] = []
        for offset in stride(from: 0, to: devices.count, by: 256) {
            let page = Array(devices[offset..<min(offset + 256, devices.count)])
            let controls = playbackDeviceControls(you: you, source: from, devices: page, privatePlayback: local)
            for (device, actions) in zip(page, controls) {
                rows.append(Screen(device: device, actions: actions, source: from?.key,
                                   session: from?.state.session?.deviceIdentity, generation: player?.playbackGeneration,
                                   local: device.key == you ? localOutput : nil))
            }
        }
        return rows.sorted { a, b in
            if a.section != b.section { return a.section < b.section }
            if (a.device.key == you) != (b.device.key == you) { return a.device.key == you }
            let order = a.name.localizedCaseInsensitiveCompare(b.name)
            return order == .orderedSame ? a.id < b.id : order == .orderedAscending
        }
    }

    func canSelect(_ screen: Screen) -> Bool {
        guard screen.device.key != screen.source, screen.device.presence == .online else { return false }
        return screen.actions.active && screen.device.routing?.group != nil
    }

    func select(_ screen: Screen) {
        guard !busy, let live = current(screen), canSelect(live),
              live.device.routing?.group?.member == screen.device.routing?.group?.member,
              live.device.state.session?.deviceIdentity == screen.device.state.session?.deviceIdentity else { return }
        followArrival(live.device.key)
        notice = nil
    }

    private func current(_ screen: Screen) -> Screen? {
        screens.first {
            $0.device.key == screen.device.key && $0.source == screen.source && $0.session == screen.session
                && $0.generation == screen.generation && $0.local == screen.local
        }
    }

    func move(_ screen: Screen) {
        guard !busy, let session = screen.actions.transfer, current(screen)?.actions.transfer == session else {
            notice = "Playback changed. Choose the device again."
            return
        }
        notice = nil
        selected = screen.source
        moveSession = rosterSources.first(where: { $0.source == screen.source })?.id
        link.move(session, to: screen.device.key)
    }

    private func moved(_ destination: DeviceKey, status: FerrexRemoteCoreFfi.Status) {
        switch status {
        case .accepted:
            moveDestination = destination
        case .confirm(let replacing):
            guard showing && devicesOpen,
                  let screen = screens.first(where: { $0.device.key == destination && $0.device.presence == .online }),
                  let session = screen.device.state.session, session.id == replacing else {
                link.cancelMove()
                notice = "Playback changed. Choose the device again."
                return
            }
            replacement = Replacement(screen: screen, expected: session.deviceIdentity, route: nil)
        case .done:
            pendingScreen = nil
            selected = destination
            selectedPlayback = moveSession
            moveSession = nil
            moveDestination = nil
            replacement = nil
        case .failed(let reason):
            moveSession = nil
            moveDestination = nil
            replacement = nil
            if reason != .superseded {
                notice = "Playback couldn’t move. Check both devices and try again."
            }
        }
    }

    func cancelReplacement() {
        if let replacement, replacement.route == nil { link.cancelMove() }
        replacement = nil
    }

    func replacementScreen(_ answer: Replacement) -> Screen? {
        guard let live = current(answer.screen), live.device.presence == .online,
              live.device.state.session?.deviceIdentity == answer.expected else { return nil }
        if let route = answer.route {
            return [live.actions.add, live.actions.moveGroup].contains(route) ? live : nil
        }
        return live.actions.transfer != nil && live.actions.transfer == answer.screen.actions.transfer ? live : nil
    }

    func confirmReplacement() {
        guard let answer = replacement else { return }
        guard let live = replacementScreen(answer) else {
            cancelReplacement()
            notice = "Playback changed. Choose the device again."
            return
        }
        replacement = nil
        if let route = answer.route {
            routeDevice(live, route, confirmed: true)
        } else {
            link.confirmMove()
        }
    }

    func routeDevice(_ screen: Screen, _ route: DeviceRoute, confirmed: Bool = false) {
        guard !busy, let actions = current(screen)?.actions,
              [actions.add, actions.remove, actions.moveGroup].contains(route) else {
            notice = "Playback changed. Choose the device again."
            return
        }
        if !confirmed && (route.replacing != nil || screen.local != nil) {
            replacement = Replacement(screen: screen, expected: route.replacing, route: route)
            return
        }
        routingGeneration = screen.generation
        approvedOutput = confirmed ? screen.local.map { (route, $0) } : nil
        request(.route(route: route))
    }

    /// Where the party's title is on this screen. A server that restarted does not know how far it
    /// got without it. Also true for a picture that stands still.
    private func place() -> DeviceStart? {
        guard room?.media != nil, !state.browsing, let output, output.current else { return nil }
        if let catalog {
            guard let target = catalog.partyTarget, let us = WatchPartyOutput.microseconds(catalog.seconds) else { return nil }
            return DeviceStart(target: target, positionUs: us, playing: catalog.playing)
        }
        guard let player, let target = player.partySource?.partyTarget, let seconds = player.position?.seconds,
              let us = WatchPartyOutput.microseconds(seconds) else { return nil }
        return DeviceStart(target: target, positionUs: us, playing: player.status == .playing)
    }

    private func prepareDevice(_ prompt: DevicePrompt) {
        var start: DeviceStart?
        let current = routingGeneration == player?.playbackGeneration && state.routing != nil && caller() != nil
        // Rust also verifies the originating request and expected session.
        // Keep the previous decoder alive until the new room is admitted.
        let reserved = current && !prompt.hosting && prompt.localRequest != nil && reservingOutput
        let occupied = localOutput != nil && !reserved
        if current, prompt.hosting, canHost, let catalog, let target = catalog.partyTarget,
           let us = WatchPartyOutput.microseconds(catalog.seconds) {
            start = DeviceStart(target: target, positionUs: us, playing: catalog.playing)
        } else if current, prompt.hosting, canHost, let player, let target = player.partySource?.partyTarget,
           let seconds = player.position?.seconds, let us = WatchPartyOutput.microseconds(seconds) {
            start = DeviceStart(target: target, positionUs: us, playing: player.status == .playing)
        } else if current, !prompt.hosting, !occupied, let player, let caller = caller() {
            origin = Origin(generation: player.playbackGeneration, caller: caller, started: now(),
                            admission: AdmissionOutput(previous: localOutput))
        }
        step(.prepare(prompt: prompt, accepting: false, occupied: occupied || !current, session: nil, start: start))
    }
}

private extension FerrexRemoteCoreFfi.Session {
    var deviceIdentity: DeviceSession { DeviceSession(id: id, ownerRev: ownerRev, item: item.id) }
}
