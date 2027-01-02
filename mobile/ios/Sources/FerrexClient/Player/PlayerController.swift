import Foundation
import Observation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// The foreground player for Play from Detail (slice 10): Android's
/// `PlayIntentSession` and player host on iOS.
///
/// - Rust's play intent (`PlayIntentHandle`) decides whether and where a Play
///   starts. A saved start reads the server's progress fresh
///   (`MediaProgressRead`, Android's resume read); the session change and the
///   page's Back reach Rust before any late result (I2).
/// - A launch opens the shell's playback layer over the frame Play was pressed
///   on (`playStarted`); when that frame is no longer on top, the launch is
///   abandoned. The owner then plays the file on the engine Rust picks and
///   writes the server's progress.
/// - Closing, the end of the file and a navigation that stops the layer stop
///   the owner, end the layer and bump `changes` once the owner's last
///   progress write is answered, so the detail page reads its watch state
///   again and sees it.
/// - Failures map to `PlayerFailure`; Retry starts the same item again from
///   where it stopped (an explicit start), or from its original start.
@MainActor
@Observable
final class PlayerController: DetailPlaybackRequesting, ShellPlaybackSlot {
    enum Status: Hashable, Sendable {
        case idle
        /// Rust's resolving copy while the saved position is read.
        case resolving(String)
        case loading
        case buffering
        case playing
        case paused
        case failed(PlayerFailure)
    }

    /// The player is on screen.
    private(set) var presented = false
    private(set) var title = ""
    @ObservationIgnored var diagnostics: NativeDiagnostics?
    private(set) var status: Status = .idle {
        didSet {
            guard oldValue != status else { return }
            tellWaiting()
            guard let diagnostics else { return }
            // Do not forward the title, position, resolution copy or error.
            let event: NativeDiagnosticEvent = switch status {
            case .resolving: .playbackResolving
            case .loading: .playbackLoading
            case .playing: .playbackPlaying
            case .paused: .playbackPaused
            case .buffering: .playbackBuffering
            case .failed: .playbackFailed
            case .idle: .playbackStopped
            }
            diagnostics.record(event)
        }
    }

    let owner: any PlaybackOwnerPort
    let story: StoryController
    private(set) var catchingUp = false
    private(set) var catchUpNotice: String?
    @ObservationIgnored private var catchUpTask: Task<Void, Never>?
    @ObservationIgnored private weak var storyData: LiveClientData?
    let preferences: (any FerrexPreferenceStore)?
    private let records: (any DetailRecordSource)?
    /// The episodes to choose from, where there is more than one.
    private(set) var episodes: PlayerEpisodeQueue?
    /// What is known of the order that this episode belongs to.
    private(set) var order = PlayerEpisodeOrder.pending
    @ObservationIgnored private var ticketOrder: (sequence: [String]?, stops: [String]) = (nil, [])
    /// The pause between this and what comes next.
    let cut = PlayerCut()
    var party: WatchParty?
    private(set) var channel: ChannelPlayerSession?
    @ObservationIgnored weak var libraryStore: BrowseStore?
    var playbackGeneration: Int { generation }
    var partySource: NativePlaybackRequest? {
        guard channel == nil, !catchingUp, !story.showing || story.room != nil, cut.stage == nil, var source = launched else { return nil }
        source.storyStart = false
        return source
    }
    var channelSource: NativePlaybackRequest? {
        guard let channel, let launch = channel.launch, launch == launched?.channelLaunchID,
              !channel.changing, !channel.done, status == .playing || status == .paused || status == .buffering else { return nil }
        return launched
    }
    @ObservationIgnored private var startPaused = false
    /// Bumped whenever a playback closes.
    let changes = PlaybackChanges()
    @ObservationIgnored weak var layers: (any PlaybackLayerHost)?
    private let readiness: any DetailReadinessProviding
    private let send: ClientRequestSend
    private let clock: any PresentationClock
    private let intent = PlayIntentHandle()
    /// The ready session's authority; nil while signed out.
    @ObservationIgnored private var authority: Authority?
    /// The request the current activation plays.
    @ObservationIgnored private var request: DetailPlayRequest?
    @ObservationIgnored private var layer: OpId?
    /// The request handed to the owner, while its playback is followed.
    @ObservationIgnored private var launched: NativePlaybackRequest?
    /// Launched, and the owner has not yet reported this request's admission.
    @ObservationIgnored private var awaitingAdmission = false
    @ObservationIgnored private var lastSeconds: Double?
    /// What would play the title that has just failed, if the viewer agreed.
    private var offered: FilmSource?
    /// What the owner has heard about `together`.
    @ObservationIgnored private var toldTogether = false
    @ObservationIgnored private var reads: [OpId: Task<Void, Never>] = [:]
    @ObservationIgnored private var tap: PlaybackDiagnostics.Span?
    @ObservationIgnored private var playTask: Task<Void, Never>?
    private var generation = 0
    /// How long a closed playback's last progress write may hold the page's
    /// re-read (`changes`) before it reads anyway.
    @ObservationIgnored var progressWait: Duration = .seconds(2)
    /// The playback close `changes` announces once its last write is answered.
    @ObservationIgnored private var pendingChange: UUID?
    /// What comes next waits for the server, and is asked for again until it answers.
    private var absence: Absence? {
        didSet { tellWaiting() }
    }
    var awaitsServer: Bool { absence != nil || channel?.awaitsServer == true }
    @ObservationIgnored private var nextTry: Task<Void, Never>?
    @ObservationIgnored var patience = Patience()

    init(owner: any PlaybackOwnerPort, readiness: any DetailReadinessProviding, send: @escaping ClientRequestSend,
         clock: any PresentationClock, layers: (any PlaybackLayerHost)?,
         records: (any DetailRecordSource)? = nil, preferences: (any FerrexPreferenceStore)? = nil,
         storyData: LiveClientData? = nil) {
        self.owner = owner
        let native = (owner as? LivePlaybackOwner)?.owner
        let story = StoryController(owner: native, preferences: preferences)
        self.story = story
        self.storyData = storyData
        self.records = records
        self.preferences = preferences
        self.readiness = readiness
        self.send = send
        self.clock = clock
        self.layers = layers
        cut.player = self
        story.permitted = { [weak self] in
            guard let self else { return false }
            return self.canObserveStory && self.story.room == self.party?.storyRoom
        }
        story.partyTime = { [weak self] in self?.party?.storyTime($0) }
        native?.onStoryObservation = { [weak story] file, value in story?.observe(file: file, value: value) }
        native?.onStoryInvalidated = { [weak story] in story?.leave(resume: false) }
        native?.onStorySeek = { [weak story] in story?.clearExchangeClock() }
        native?.onServerBoot = { [weak self] boot in self?.party?.answered(boot) }
        changes.session = (owner as? LivePlaybackOwner)?.owner.session
        (owner as? LivePlaybackOwner)?.owner.onChannelTransport = { [weak self] launch, playing in
            guard let self, let channel = self.channel, channel.launch == launch else { return }
            if playing { channel.resume() }
            else { channel.paused(self.owner.channelPosition) }
        }
        watchOwner()
    }

    /// Slice A has no minimized player: the Now Playing bar stays hidden.
    var nowPlaying: ShellNowPlaying? { nil }
    var engine: NativePlaybackEngine? { owner.engine }
    var position: PlaybackPosition? { owner.position }
    /// The failure offers Retry.
    var canRetry: Bool {
        guard channel == nil else { return false }
        if case .failed(let failure) = status { return failure.retries && request != nil }
        return false
    }

    // MARK: Session

    /// Every session phase, as the shell follows it: a ready session's
    /// authority becomes Rust's; another session, or none, closes the player.
    /// A reconnect or an outage the grant still covers keeps it.
    func follow(_ phase: ShellSessionPhase) {
        switch phase {
        case .pending:
            return
        case .signedOut:
            party?.reset()
            authority = nil
            if busy { close() }
        case .ready(let scope):
            let next = scope.authority
            let changed = authority.map { !Self.sameSession($0, next) } ?? false
            authority = next
            if changed {
                party?.reset()
                step(.authorityChanged(authority: next))
                if busy { close() }
            }
        }
    }

    private var busy: Bool { presented || request != nil || layer != nil || launched != nil }

    /// The same account, server and session generation (a library scan's new
    /// corpus revision is the same session).
    private static func sameSession(_ a: Authority, _ b: Authority) -> Bool {
        a.account == b.account && a.server == b.server && a.epoch == b.epoch
    }

    // MARK: Play

    /// A catalog stream cannot replace a room, channel or pending ordinary play.
    var acceptsCatalogStart: Bool {
        !busy && party?.room == nil && party?.checking != true && authority != nil
    }

    /// A film plan is a reference to this player's normal file and watch ledger.
    /// Resolve it again through Detail and reject a different target or file.
    func playCatalogTitle(_ route: BrowseDetailRoute, file: String, caller: CallerToken,
                          replay: Bool = false, current: @MainActor () -> Bool) async -> Bool {
        guard acceptsCatalogStart, let records, current(),
              case .loaded(let record, let freshness) = await records.record(for: route.item),
              acceptsCatalogStart, current() else { return false }
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: route.item, record: record,
            freshness: freshness, readiness: readiness.readiness))
        guard let value = plan.targets.item, value.subject.media == route.item.media,
              value.subject.kind == route.item.kind, value.subject.library == route.item.library,
              value.subject.file.id == file else { return false }
        play(DetailPlayRequest(target: value.target, subject: value.subject, start: replay ? .fromBeginning : .saved,
                               mpv: false, caller: caller, title: value.title))
        return true
    }

    // Ask only for the eligible detail target. This is a read of the source,
    // never enrollment, a pause lookup or playback preparation.
    func storyAvailable(for file: String) async -> Bool {
        await detailStory(for: file)?.catchUp == true
    }

    func detailStory(for file: String) async -> DetailStoryAccess? {
        guard let id = UUID(uuidString: file), let storyData, let session = storyData.featureSession,
              let authority, Self.sameSession(authority, session.scope.authority) else { return nil }
        let connection = StoryConnection(data: storyData, session: session)
        guard let source = try? await connection.source(id), !Task.isCancelled,
              storyData.featureSession == session, let current = self.authority,
              Self.sameSession(current, authority) else { return nil }
        let tools = source.tools == true && source.file_revision?.isEmpty == false
        return DetailStoryAccess(catchUp: source.enabled || (session.fullAccess && source.can_manage == true),
                                 places: tools ? PlaceAccess(source: source, connection: connection) : nil)
    }

    var catchUpBlocker: String? {
        if party?.room != nil || party?.checking == true || party?.showing == true {
            return "Catch me up is available when you’re watching on your own."
        }
        if channel != nil || busy { return "Close the current player to catch up." }
        if authority == nil { return "Sign in to use Story." }
        return nil
    }

    func play(_ request: DetailPlayRequest) {
        if request.originalPlace != nil {
            // A repair is a normal explicit start, including on Retry.
            // Never send its private resume snapshot to a shared queue.
            guard !request.mpv, !request.catchUp, channel == nil, party?.room == nil,
                  party?.checking != true, party?.showing != true else { return }
        }
        if request.catchUp {
            guard catchUpBlocker == nil, !request.mpv else { return }
            activate(request, paused: true)
            return
        }
        if party?.offer(request) == true { return }
        party?.retire()
        activate(request, paused: false)
    }

    /// The server has replaced this occurrence. Stop the previous owner
    /// immediately, retaining the cover until the new edition is resolved.
    func switchingPartyTitle(_ title: String) {
        cut.forget()
        replaceCurrent(keepLayer: false)
        episodes = nil
        order = .pending
        request = nil
        lastSeconds = nil
        self.title = title
        status = .loading
    }

    func playInParty(_ request: DetailPlayRequest) {
        guard !request.catchUp, request.originalPlace == nil else { return }
        activate(request, paused: true)
    }

    private func activate(_ request: DetailPlayRequest, paused: Bool, queue: PlayerEpisodeQueue? = nil,
                          confirmed: Bool = false, keepLayer: Bool = false, afterCut: Bool = false) {
        guard let authority else { return }
        if !afterCut { cut.forget() }
        cut.stops(only: request.subject.media)
        startPaused = paused
        let tap = PlaybackDiagnostics.shared.playStart()
        if !confirmed { replaceCurrent(keepLayer: queue != nil || keepLayer) }
        episodes = queue
        order = queue.map(PlayerEpisodeOrder.known) ?? .pending
        self.tap = tap
        self.request = request
        catchingUp = request.catchUp
        title = request.title
        presented = true
        status = .loading
        var target = request.target
        // Play reads the server's progress fresh, as Android does; an explicit
        // start (Resume at, Start over) keeps its own position.
        if request.start == .saved, case .media(let media, _) = target {
            target = .media(media: media, progress: .unread)
        }
        // Rust tells only a view that has changed, and the same refusal can come twice in a row.
        step(.back)
        step(.activate(request: Activation(authority: authority, target: target, start: request.start,
                                           readiness: readiness.readiness, policy: serverResumePolicy())))
    }

    /// Starts the failed item again: from where it stopped, or its start.
    func retry() {
        if canRetry { again(from: nil) }
    }

    /// The same from the source that the server has offered for it.
    func playOffer() {
        guard let source = offer?.file else { return }
        if cut.trouble != nil { cut.agree(to: source) } else { again(from: source) }
    }

    private func again(from source: String?) {
        guard case .failed = status, var again = request else { return }
        again.catchUp = false
        if let source { again.source = source }
        if let seconds = lastSeconds, seconds > 0 { again.start = .at(seconds: seconds) }
        play(again)
    }

    /// The user closed the player.
    func close() {
        guard busy else { return }
        party?.browse()
        closePlayback()
    }

    /// The room is already idle. Never turn this dismissal into another intent.
    func closePlayback() {
        if request != nil, launched == nil, layer == nil { step(.back) }
        let played = launched != nil
        stopFollowing()
        if played { owner.stopPlayback() }
        let session = channel
        channel = nil
        session?.close(session?.library?.screen.playback?.programmePosition ?? owner.channelPosition)
        endLayer()
        if played { playbackChanged() }
        reset()
    }

    // MARK: Controls

    private var canObserveStory: Bool {
        presented && cut.stage == nil && launched != nil && launched?.channelLaunchID == nil && channel == nil
            && (party?.room == nil || party?.storyRoom != nil) && party?.checking != true && owner.engine != nil
            // Story knows its scenes by their times in the title's own file.
            && owner.otherFile == nil && (status == .playing || status == .paused || status == .buffering)
    }

    var canUseStory: Bool { canObserveStory && story.available }

    var originalPlace: PlaceReturn? {
        guard channel == nil, layer != nil, canChangePlayback else { return nil }
        return request?.originalPlace
    }

    /// Keep the previous resume point in this player only, even if the
    /// recovered start is in a different episode. Recheck its edition.
    func restore(_ place: PlaceReturn, generation: Int) async -> Bool {
        guard generation == self.generation, place == originalPlace,
              let access = await detailStory(for: place.target.subject.file.id)?.places,
              access.source.file_revision == place.revision, generation == self.generation,
              place == originalPlace, let request, !Task.isCancelled else { return false }
        let next = DetailPlayRequest(target: place.target.target, subject: place.target.subject,
                                     start: .at(seconds: Double(place.positionMS) / 1_000), mpv: false,
                                     caller: request.caller, title: place.target.title)
        activate(next, paused: false, keepLayer: true)
        return true
    }

    /// Never launch an item from a dismissed sheet into a later installation,
    /// or apply a local speed or episode change to a shared timeline.
    var canChangePlayback: Bool {
        guard !story.showing, cut.stage == nil, party?.room == nil, party?.checking != true, owner.engine != nil else { return false }
        return status == .playing || status == .paused || status == .buffering
    }

    var currentMarker: EpisodeMarker? {
        guard channel == nil, canChangePlayback, let position, owner.episodeMarkers.count <= 64 else { return nil }
        return owner.episodeMarkers.first { $0.active(seconds: position.seconds, duration: position.duration) }
    }

    func skip(_ marker: EpisodeMarker, generation: Int) {
        guard generation == playbackGeneration, currentMarker == marker else { return }
        seek(to: Double(marker.endMs) / 1000)
    }

    func jump(to index: Int, generation: Int) {
        guard generation == self.generation, canChangePlayback, channel == nil, layer != nil, let request,
              var queue = episodes, queue.entries.indices.contains(index), queue.index != index else { return }
        queue.index = index
        activate(queue.entries[index].request(.fromBeginning, caller: request.caller), paused: false, queue: queue)
    }

    /// How much of the film to get from here on. Everyone in a party chooses for themselves.
    func chooseQuality(_ quality: FilmQuality, generation: Int) async throws {
        guard !story.showing, generation == self.generation, owner.engine != nil else { return }
        try await owner.chooseQuality(quality)
    }

    /// How the film plays, for a viewer who looks. Another source can be another cut, and that would put everybody out of
    /// step who watches with others or on several devices. They are not asked.
    var film: NativeFilmView? {
        var film = owner.filmView()
        if !solo { film?.sources = [] }
        return film
    }

    /// Another file of the title from here on.
    func chooseSource(_ file: String, generation: Int) async throws {
        guard solo, !story.showing, generation == self.generation, owner.engine != nil else { return }
        try await owner.chooseSource(file)
    }

    /// What just failed would play from there, if the viewer agreed.
    var offer: FilmSource? { solo ? offered : nil }

    func setRate(_ value: Float, generation: Int) {
        guard generation == self.generation, canChangePlayback, (0.5...2).contains(value) else { return }
        // Changing speed interrupts the decoder clock. Take the user's
        // input at the last moving sample, before applying that change.
        if status == .playing { story.markInteraction() }
        owner.setRate(value)
    }

    func togglePlay() {
        guard !story.showing else { return }
        cancelCatchUp()
        if let party, party.controlling { party.toggle(); return }
        if let channel {
            guard !channel.changing else { return }
            switch status {
            case .playing, .buffering:
                owner.pause()
                channel.paused(owner.channelPosition)
            case .paused: channel.resume()
            default: break
            }
            return
        }
        switch status {
        case .playing, .buffering: owner.pause()
        case .paused, .loading: owner.resume()
        default: break
        }
    }

    /// Same increments as the phone player on Android and iOS Now Playing.
    func skip(by seconds: Double) {
        guard !story.showing else { return }
        if let party, party.controlling { party.skip(by: seconds); return }
        guard let position else { return }
        seek(to: position.seconds + seconds)
    }

    func seek(to seconds: Double) {
        guard !story.showing, seconds.isFinite, channel?.changing != true else { return }
        cancelCatchUp()
        var target = max(0, seconds)
        if let duration = position?.duration, duration > 0 { target = min(target, duration) }
        if let party, party.controlling { party.seek(to: target); return }
        let playing = status == .playing && (position?.duration.map { target < $0 } ?? true)
        owner.seek(seconds: target)
        cut.watch?.jumped(to: target)
        story.seeking(to: target, playing: playing)
    }

    // MARK: ShellPlaybackSlot

    func stopPlayback(_ op: OpId) {
        guard op == layer else { return }
        // Navigation already closed the layer.
        layer = nil
        close()
    }

    func presentPlayer() {
        if launched != nil { presented = true }
    }

    // MARK: Play intent

    private func step(_ event: PlayIntentEvent) {
        let result = intent.step(event: event, now: clock.now())
        if let view = result.view { show(view) }
        for effect in result.effects { run(effect) }
    }

    private func show(_ view: PlayIntentView) {
        guard request != nil else { return }
        switch view {
        case .idle: break
        case .resolving(let copy): status = .resolving(copy.en)
        case .blocked(.offline, let copy): fail(.offline(copy.en))
        case .blocked(_, let copy), .unavailable(_, let copy): fail(.refused(copy.en))
        case .launching: status = .loading
        }
    }

    private func run(_ effect: PlayIntentEffect) {
        switch effect {
        case .readProgress(let op, _, let media):
            let send = self.send
            let current = generation
            reads[op] = Task { @MainActor [weak self] in
                // Closing or switching sessions can win before the task
                // starts. Neither the old read nor a new probe belongs there.
                guard !Task.isCancelled, self?.generation == current else { return }
                let probe = PlaybackDiagnostics.shared.begin(.progressLookup, classifyUse: true)
                let answer = try? await MediaProgressRead.read(media, send: send)
                guard let self, !Task.isCancelled, self.generation == current else {
                    probe?.finish(.cancelled)
                    return
                }
                if case .success? = answer { probe?.finish() } else { probe?.finish(.failed) }
                self.reads[op] = nil
                self.step(.effect(op: op, result: Self.progressResult(answer)))
            }
        case .readNextUp(let op, _, _):
            // The server's next-up belongs to the queue slice; the page's own
            // pick plays meanwhile.
            step(.effect(op: op, result: .nextUpFailed))
        case .launch(_, let authority, let decision):
            launch(decision, authority: authority)
        case .invalidateSession:
            // The read's 401 already reached the session lifecycle through the seam.
            close()
        }
    }

    private static func progressResult(_ answer: Result<DetailProgress?, ClientCoreReadFailure>?) -> EffectResult {
        switch answer {
        case .success(let progress?)?: return .progress(fact: progress.fact)
        case .success(nil)?: return .progress(fact: .absent)
        case .failure(.response(.Unauthorized))?: return .progressFailed(failure: .unauthorized)
        default: return .progressFailed(failure: .unavailable)
        }
    }

    private func launch(_ decision: LaunchDecision, authority: Authority) {
        guard let request, DetailKey.canonical(decision.media) == DetailKey.canonical(request.subject.media),
              let file = UUID(uuidString: request.subject.file.id),
              let logical = UUID(uuidString: request.subject.media) else {
            fail(.failed)
            return
        }
        guard let opened = layer ?? layers?.playStarted(caller: request.caller) else {
            // The page Play was pressed on is no longer on top: abandon it.
            step(.back)
            close()
            return
        }
        layer = opened
        let subject = request.subject
        var native = NativePlaybackRequest(
            authority: authority, file: file, logical: logical, kind: subject.kind == .episode ? .episode : .movie,
            title: request.title, startMS: decision.startMs,
            facts: EngineFacts(fileExtension: subject.file.fileName.map { ($0 as NSString).pathExtension },
                               videoCodec: subject.file.videoCodec, audioCodec: subject.file.audioCodec,
                               colorTransfer: subject.file.colorTransfer, localEngine: true, primaryRefused: false),
            intent: decision.intent)
        native.startPaused = startPaused
        native.storyStart = request.catchUp && startPaused && channel == nil
        native.nextEpisode = episodes != nil
        native.source = request.source
        native.together = together || request.fromPlace
        toldTogether = native.together
        if let channel {
            guard let id = channel.launch, let confirmed = channel.view, let item = confirmed.load,
                  item.mediaId == DetailKey.canonical(request.subject.media) else { fail(.failed); return }
            native.channelLaunchID = id
            native.startMS = confirmed.startMs
        } else if let programme = party?.room?.programme, programme.live != nil {
            guard let token = programme.occurrence, let id = UUID(uuidString: token) else { fail(.failed); return }
            native.channelOccurrence = id
        }
        launched = native
        awaitingAdmission = true
        lastSeconds = nil
        status = .loading
        generation += 1
        let current = generation
        let owner = self.owner
        let detail = self.detail
        let tap = self.tap
        self.tap = nil
        playTask = Task { @MainActor [weak self] in
            guard !Task.isCancelled, self?.generation == current else { tap?.finish(.cancelled); return }
            tap?.finish()
            do {
                try await owner.play(native, tap: tap)
                guard let self, self.generation == current else { return }
                self.awaitingAdmission = false
                self.absence = nil
                self.ownerChanged()
                if self.generation == current, self.catchingUp, native.storyStart {
                    self.openStory(for: native, generation: current)
                }
                // A channel can play an episode, but only its acknowledged programme
                // supplies navigation. Never load the ordinary series queue for it.
                let sequence = self.party?.room == nil ? owner.episodeSequence : nil
                if self.generation == current { self.ticketOrder = (sequence, sequence == nil ? [] : owner.episodeStops) }
                if self.generation == current, self.channel == nil, subject.kind == .episode,
                   self.episodes == nil || self.episodes?.profiled == true || sequence != nil,
                   !self.startPaused || native.storyStart, let records = self.records {
                    self.episodes = nil
                    self.order = .pending
                    let order = await PlayerEpisodeQueue.load(subject, records: records, sequence: sequence,
                                                              stops: self.ticketOrder.stops)
                    guard !Task.isCancelled, self.generation == current else { return }
                    self.order = order
                    if case .known(let queue) = order, queue.entries.count > 1 { self.episodes = queue }
                }
            } catch {
                guard let self, self.generation == current else { return }
                self.awaitingAdmission = false
                if let failure = PlayerFailure(admission: error, detail: detail) {
                    self.fail(failure)
                } else if self.owner.phase == .idle {
                    // Not superseded by this player (that bumps `generation`),
                    // and the owner keeps nothing of it: a withdrawal the
                    // session survived dropped the admission. Retry asks again.
                    self.fail(.accessLapsed)
                } else {
                    // Superseded: the owner's own playback says what happened.
                    self.ownerChanged()
                }
            }
        }
    }

    /// The file's container and codecs, for "This device can't play this file".
    private var detail: String? {
        guard let file = request?.subject.file else { return nil }
        let parts = [file.fileName.map { ($0 as NSString).pathExtension.uppercased() }.flatMap { $0.isEmpty ? nil : $0 },
                     file.videoCodec, file.audioCodec].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: ", ")
    }

    // MARK: Owner

    /// Follows the owner's playback for as long as the player lives.
    private func watchOwner() {
        withObservationTracking {
            _ = owner.phase
            _ = owner.position
            _ = owner.channelPosition
            _ = channel?.awaitsServer
            _ = channel?.library
            _ = party?.room
            _ = party?.checking
            _ = party?.storyRoom
            _ = storyData?.features.session
            _ = readiness.readiness
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                self?.tellWaiting()
                self?.ownerChanged()
                self?.watchOwner()
            }
        }
    }

    private func ownerChanged() {
        guard launched != nil else { return }
        if let position = owner.position, owner.engine != nil { lastSeconds = position.seconds }
        let phase = owner.phase
        if awaitingAdmission {
            switch phase {
            case .loading, .buffering, .playing, .paused: awaitingAdmission = false
            default: return // an earlier item's state, before this request is admitted
            }
        }
        let loaded = [.buffering, .playing, .paused].contains(phase)
        if loaded {
            // It is there. The server remembers the source, and the viewer may choose another one from now on.
            request?.source = nil
            request?.fromPlace = false
        }
        if toldTogether != together, together || loaded {
            toldTogether = together
            owner.watchTogether(together)
        }
        switch phase {
        // Nobody closed it here: its access was withdrawn before the film was there again.
        case .idle: if !letGoOfHeld() { fail(.accessLapsed) }
        case .loading: if status != .loading { status = .loading }
        case .buffering: if status != .buffering { status = .buffering }
        case .playing:
            if catchingUp { cancelCatchUp() }
            if status != .playing { status = .playing }
            channel?.observed(owner.channelPosition)
            cut.opened()
            cut.resumed()
        case .paused:
            if status != .paused { status = .paused }
            cut.opened()
        case .ended: finish()
        case .stopped(let stop):
            if stop != .parked, letGoOfHeld() { break }
            party?.browse()
            if let failure = PlayerFailure(stop: stop, positionSeconds: lastSeconds, detail: detail) {
                fail(failure)
            } else {
                status = .paused // parked: Play loads it again at its position
            }
        }
        if canObserveStory, let launched, let storyData, let session = storyData.featureSession,
           Self.sameSession(launched.authority, session.scope.authority) {
            story.follow(file: launched.file, connection: StoryConnection(data: storyData, session: session),
                         room: party?.storyRoom)
        } else {
            // A room check or buffering transition can temporarily hide
            // Story without replacing the movie in the decoder.
            story.suspend()
        }
        if solo {
            // After an error the same film may be tried again. What was seen of it stays until then.
            if let launched { cut.follow(launched.file, plays: status == .playing) }
        } else {
            cut.forget()
            cut.follow(nil, plays: false)
        }
    }

    // MARK: Between two episodes

    /// Only this screen says what plays: no room, no channel, and nothing on its way to or from another device.
    var solo: Bool {
        !together && party?.checking != true && party?.moveDestination == nil && party?.state.routing == nil
    }

    /// A room or a channel says where the film is, also to other screens.
    private var together: Bool { channel != nil || party?.room != nil }

    var autoplays: Bool {
        let key = SettingsPreferenceKeys.autoplayNextEpisode
        return preferences?.value(key) ?? key.defaultValue
    }

    /// The episode or film that plays here, or did until just now.
    var media: MediaKey? { request?.subject.media }

    /// The owner waits for a session that does not come back, and has nothing to say about it.
    func gaveUpWaiting() {
        if launched != nil, status == .paused, owner.engine == nil { fail(.accessLapsed) }
    }

    /// Something is loaded that can be paused, and goes on from the same picture.
    var holdsItem: Bool {
        guard launched != nil, owner.engine != nil else { return false }
        return status == .playing || status == .paused || status == .buffering
    }

    /// Reads the library again for what comes after an episode that is over.
    func lookUp(_ subject: DetailPlaybackSubject) async -> PlayerEpisodeOrder {
        guard let records else { return .unknown }
        return await PlayerEpisodeQueue.load(subject, records: records, sequence: ticketOrder.sequence, stops: ticketOrder.stops)
    }

    /// The same start as Next in the controls, on the page that is open already.
    func openNext(_ index: Int, in queue: PlayerEpisodeQueue, start: StartRequest, caller: CallerToken, from source: String?) {
        var queue = queue
        queue.index = index
        var request = queue.entries[index].request(start, caller: caller)
        request.source = source
        activate(request, paused: false, queue: queue, afterCut: true)
    }

    func playAgain(_ request: DetailPlayRequest) {
        var again = request
        again.start = .fromBeginning
        again.catchUp = false
        again.originalPlace = nil
        // A room is asked first, as by Play on any other page.
        guard solo else { return play(again) }
        activate(again, paused: false, keepLayer: true)
    }

    /// What was on its way does not come, or what waited is gone. The page stays, and a late answer changes nothing.
    func letGo() {
        let played = launched != nil
        stopFollowing()
        if played { owner.stopPlayback() }
        clearItem()
        if played { playbackChanged() }
    }

    private func letGoOfHeld() -> Bool {
        guard cut.released() else { return false }
        letGo()
        return true
    }

    private func clearItem() {
        status = .idle
        request = nil
        episodes = nil
        order = .pending
        lastSeconds = nil
    }

    /// The file played to its end; the owner wrote its whole duration.
    private func finish() {
        if let channel {
            let end = owner.channelPosition
            _ = stopProgramme()
            channel.ended(end)
            return
        }
        let order = self.order
        let alone = solo
        if alone { cut.collect(request, order: order, film: owner.playedFilm) }
        party?.browse(finished: true)
        stopFollowing()
        owner.stopPlayback()
        clearItem()
        playbackChanged()
        // The page stays open for what comes next, or for the end of it.
        if alone, cut.begin(order) { return }
        endLayer()
        reset()
    }

    private func fail(_ failure: PlayerFailure) {
        if waits(out: failure) { return }
        if let channel {
            let position = stopProgramme()
            switch failure {
            case .streamLost: channel.failed(position, interrupted: true)
            case .notAllowed: channel.failed(position, saying: failure.message)
            // The title is not to blame, and nobody is there who could be told.
            case _ where failure.isAbsence: channel.interrupted()
            default: channel.failed(position)
            }
            return
        }
        // Where the owner was not asked for this title yet, its offer is for the one before.
        let offered = launched == nil ? nil : owner.offer
        // What follows did not open. The page that opened it stays, with the ending and another try.
        if cut.failed(failure.message) {
            diagnostics?.record(.playbackFailed)
            tap?.finish(.failed)
            tap = nil
            letGo()
            self.offered = offered
            return
        }
        party?.browse()
        cut.forget()
        tap?.finish(.failed)
        tap = nil
        let played = launched != nil
        stopFollowing()
        self.offered = offered
        endLayer()
        if played { playbackChanged() }
        status = .failed(failure)
        presented = true
    }

    // MARK: While the server is away

    struct Patience {
        /// Between two tries. The last one is also for all that follow.
        var pauses: [Duration] = [.seconds(1), .seconds(2), .seconds(4), .seconds(5)]
        var limit = Duration.seconds(120)
    }

    struct Absence {
        let since = ContinuousClock.now
        private(set) var tries = 0

        /// How long to wait before the next try. Nil once it has been too long for a restart.
        mutating func pause(_ patience: Patience) -> Duration? {
            guard since.duration(to: .now) < patience.limit,
                  let pause = patience.pauses.dropFirst(tries).first ?? patience.pauses.last else { return nil }
            tries += 1
            return pause
        }
    }

    /// What comes next waits for a server that is away: one that restarts is back within a minute or so. False for any
    /// other failure, after too long, and for a title that somebody starts from its page. They are better told at once.
    private func waits(out failure: PlayerFailure) -> Bool {
        guard failure.isAbsence, request != nil, channel != nil || (solo && episodes != nil) else { return false }
        var absence = self.absence ?? Absence()
        guard let pause = absence.pause(patience) else { return false }
        let played = launched != nil
        stopFollowing(waiting: absence)
        if played { owner.stopPlayback() }
        status = .loading
        owner.lookForServer()
        nextTry = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: pause) } catch { return }
            guard let self, let request = self.request else { return }
            // What played before has been stopped already. A pause between two episodes stays the page that waits.
            self.activate(request, paused: false, queue: self.episodes, confirmed: true, afterCut: self.cut.stage != nil)
        }
        return true
    }

    /// Whether playback here stands still, and for want of an answer from the server.
    private func tellWaiting() {
        let stands = switch status {
        // A title from the library plays on a page of its own, over this one.
        case .resolving, .loading, .buffering: channel?.library == nil || channel?.awaitsServer == true
        // A channel goes on from a pause only once the server has heard of it.
        case .paused: channel?.awaitsServer == true
        case .idle, .playing, .failed: false
        }
        party?.restart.playback(stands: stands, waits: awaitsServer || !readiness.readiness.networkActions)
    }

    /// A new Play replaces what plays.
    private func replaceCurrent(keepLayer: Bool) {
        if channel != nil { closePlayback(); return }
        let played = launched != nil
        stopFollowing()
        if played { owner.stopPlayback() }
        if !keepLayer { endLayer() }
        if played { playbackChanged() }
    }

    /// Tells the page that a playback closed once the owner's last progress
    /// write is answered, so its re-read shows the new resume point or
    /// Watched (Android reads again on `onProgressCommitted`). A write that
    /// hangs holds it at most `progressWait`.
    private func playbackChanged() {
        let token = UUID()
        pendingChange = token
        let owner = self.owner
        let wait = progressWait
        Task { @MainActor [weak self] in
            await owner.progressWritten()
            self?.announceChange(token)
        }
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: wait)
            self?.announceChange(token)
        }
    }

    private func announceChange(_ token: UUID) {
        guard pendingChange == token else { return }
        pendingChange = nil
        changes.bump()
    }

    /// Only the originally admitted, personal, still-paused installation can
    /// consume a details shortcut. Failure leaves the film ready for Play.
    private func openStory(for start: NativePlaybackRequest, generation: Int) {
        catchUpTask = Task { @MainActor [weak self] in
            for _ in 0..<100 {
                guard !Task.isCancelled, let self, self.catchingUp, self.generation == generation else { return }
                guard self.launched == start, self.party?.room == nil, self.party?.checking != true,
                      self.party?.showing != true, self.channel == nil, !self.story.showing,
                      self.status == .paused || self.status == .loading || self.status == .buffering else {
                    self.cancelCatchUp()
                    return
                }
                if self.status == .paused {
                    if self.story.presentCatchUp(file: start.file, at: start.startMS) {
                        self.cancelCatchUp()
                        return
                    }
                    if self.story.sourceUnavailable || self.storyData?.featureSession == nil
                        || self.owner.otherFile != nil { break }
                }
                do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            }
            guard let self, !Task.isCancelled, self.generation == generation, self.catchingUp else { return }
            self.cancelCatchUp()
            self.catchUpNotice = "Story couldn’t open for this video. Tap Play to continue from here."
        }
    }

    func cancelCatchUp() {
        catchUpTask?.cancel()
        catchUpTask = nil
        catchingUp = false
        catchUpNotice = nil
    }

    private func stopFollowing(waiting: Absence? = nil) {
        cancelCatchUp()
        story.retire()
        tap?.finish(.cancelled)
        tap = nil
        for read in reads.values { read.cancel() }
        reads.removeAll()
        playTask?.cancel()
        playTask = nil
        nextTry?.cancel()
        nextTry = nil
        absence = waiting
        generation += 1
        launched = nil
        awaitingAdmission = false
        offered = nil
        cut.rests()
    }

    private func endLayer() {
        if let layer { layers?.playbackEnded(layer) }
        layer = nil
    }

    private func reset() {
        cut.close()
        presented = false
        title = ""
        clearItem()
    }
}

// MARK: Channel engine

extension PlayerController: ChannelEngine {
    var canTune: Bool { !busy && authority != nil && owner.substrateReady && party?.room == nil && party?.checking != true }

    /// Claim the caller's existing frame before sending anything. Switching
    /// items keeps this layer open, even when the underlying view has gone.
    @discardableResult
    func playChannel(_ action: ChannelTune, title: String, caller: CallerToken, port: any ChannelPlaybackPort) -> Bool {
        guard canTune, action != .exit, let opened = layers?.playStarted(caller: caller) else { return false }
        layer = opened
        let selection = ChannelPlayerSession(title: title, caller: caller, port: port, player: self, patience: patience)
        channel = selection
        self.title = title
        status = .resolving("Checking channel…")
        presented = true
        selection.begin(action)
        return true
    }

    func playConfirmed(_ session: ChannelPlayerSession, request: DetailPlayRequest) {
        guard session === channel, layer != nil, authority != nil, session.launch != nil else {
            session.close(nil)
            return
        }
        activate(request, paused: false, confirmed: true)
    }

    func resolveLibrary(_ session: ChannelPlayerSession, item: ContentId, position: UInt64, launch: UUID) async throws -> CatalogBrowser {
        guard let store = libraryStore, let features = store.features else { throw ChannelDeliveryError.changed }
        // There is no session without a server, and the one after an outage is another one.
        guard let visit = features.session,
              let browser = features.libraryBrowser(permitted: { [weak store, weak session, weak self] in
                  guard let self, let session, session === self.channel, self.layer != nil,
                        self.authority != nil, store?.authority == visit.scope.authority, store?.listening == nil else { return false }
                  return session.acceptsLibrary(launch)
              }) else { throw ChannelDeliveryError.away }
        do {
            try await browser.enterProgramme(item, position: position)
            guard browser.current, session === channel else { throw ChannelDeliveryError.changed }
            return browser
        } catch {
            browser.close()
            switch error {
            case NativeRequestError.unreachable, NativeRequestError.notReady: throw ChannelDeliveryError.away
            case _ where features.session != visit: throw ChannelDeliveryError.away
            default: throw error
            }
        }
    }

    func lookForServer() { owner.lookForServer() }

    func resumeConfirmed(_ session: ChannelPlayerSession) {
        if session === channel, let video = session.library?.screen.playback { video.play(); return }
        guard session === channel, let id = session.launch, id == launched?.channelLaunchID else { return }
        owner.resume()
    }

    func changeProgramme(_ action: ChannelControl, generation: Int) {
        guard generation == self.generation, let session = channel, session.allows(action), let id = session.launch,
              id == launched?.channelLaunchID, !awaitingAdmission else { return }
        let position = stopProgramme()
        session.navigate(action, position: position)
    }

    /// Detach old native callbacks before stopping the current engine.
    private func stopProgramme() -> NativeChannelPosition? {
        let wasPlaying = launched != nil
        stopFollowing()
        if wasPlaying { owner.stopPlayback() }
        request = nil
        lastSeconds = nil
        status = .resolving("Checking channel…")
        return owner.channelPosition
    }

    func channelFinished(_ session: ChannelPlayerSession, failure: String?) {
        guard channel === session else { return }
        channel = nil
        _ = stopProgramme()
        endLayer()
        changes.bump()
        reset()
        if let failure {
            status = .failed(.refused(failure))
            presented = true
        }
    }
}
