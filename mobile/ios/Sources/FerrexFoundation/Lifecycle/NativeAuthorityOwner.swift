#if os(iOS)
import AVFoundation
import Foundation
import MediaAccessibility
import UIKit
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// Composition root for the engineering and product apps. Rust owns connection
/// authority and resume policy; native generations fence only resources, async
/// work and observations. Product screens read `session` and talk to the
/// server through `send(_:)` and `openWebSocket(_:)` (NativeSession.swift).
///
/// App state is never a loss of authority, as on the Android phone: resign
/// active, the background, a lock, an interruption, a route change or a network
/// change withdraws nothing. Playing media keeps playing in the background
/// (UIBackgroundModes audio); a paused item stays offered for
/// `pausedGraceUS` in the background; a process suspension parks a loaded
/// item and dials a direct route again on wake. Sign-out, another account or
/// server, and refused or lapsed access still tear down in the fenced order.
@MainActor
public final class NativeAuthorityOwner {
    public struct Item: Identifiable, Sendable {
        /// The media file.
        public let id: UUID
        public let title: String
        /// The movie the file belongs to, for its watch progress.
        let movie: UUID
        let browseID: UUID
        /// What the browse knows of the file (its name's extension).
        let facts: EngineFacts
    }
    public let player: AVPlayer
    public var onChange: (@MainActor () -> Void)?
    /// The local decoder (VLCKit) for files Rust routes away from AVPlayer.
    /// Its surface is shown while `playback.engine` is `.local`.
    let local: LocalPlaybackTransport
    public var localSurface: UIView { local.engine.view }
    public private(set) var items: [Item] = []
    private var browseAttempt = UUID()
    /// Typed, observable session state and the lifecycle's recovery actions.
    public let session: NativeSession
    /// Typed, observable playback of `play(_:)` requests: phase, engine and
    /// observation, and whether playback can be admitted now.
    public let playback: NativePlaybackState
    /// Work only the app can do, for recovery actions it said it can execute.
    public var onHostRequest: (@MainActor (NativeHostRequest) -> Void)?
    /// The run of the server that answered. It has another name after each restart.
    public var onServerBoot: (@MainActor (String) -> Void)?
    /// Free-form engineering playback note (browse and checkpoint outcomes).
    /// Product screens route on `session.state`, never on this text.
    public private(set) var engineeringNote: String?
    public private(set) var observation: NativeMediaSession.Observation?
    /// Why the chosen item stopped while the session stayed ready; nil while
    /// an item plays, before any item, and once the session ends.
    public private(set) var playbackStop: NativePlaybackStop?
    /// Android's paused grace (`FerrexPlaybackService.PAUSED_GRACE_MS`): a
    /// paused item stays offered this long while the app is in the background,
    /// then it is released for good (`NativePlaybackStop.pausedTooLong`).
    public static let pausedGraceUS: UInt64 = 600_000_000
    /// A background heartbeat gap longer than this means the process was suspended.
    static let suspensionGapUS: UInt64 = 5_000_000
    public private(set) var deviceID: UUID?
    public var canBrowse: Bool { lifetime?.isCurrent == true && cachePermit != nil }

    private let store: any SecretStore
    private let vault: SessionVault
    private let cache: ScopedContentCache
    let connection: any NativeConnectionPort
    private let platformEvents: Bool
    let transport: CookiePlaybackTransport
    var driver: PresentationLifecycleDriver?
    private var ticket: SessionVault.Ticket?
    var candidate: SessionVault.Credentials?
    private var selected: Selection?
    private var provider: (server: String, url: URL)?
    public var playerSignInURL: URL? {
        guard let provider, provider.server == selected?.server else { return nil }
        return provider.url
    }
    private var requestedInput: String?
    var operation = UUID()
    private var tasks: [UUID: Task<Void, Never>] = [:]
    private var routeTask: Task<ConnectionProfile, Error>?
    private var authority: Authority?
    private var access: AccessSnapshot?
    private var verifiedDeadline: UInt64?
    var lifetime: NativeResourceLifetime?
    private var cachePermit: ScopedContentCache.Permit?
    private var currentMedia: UUID?
    private var catalogMedia: NativeMediaSession?
    private weak var broadcastPlayer: AVPlayer?
    private var savedMediaLogin: UUID?

    /// The request whose item is loaded (`currentMedia` is its file).
    private var currentRequest: NativePlaybackRequest?
    /// Includes the final engine observation after the item is released.
    /// Consumers must match their exact local launch before using it.
    public private(set) var channelPosition: NativeChannelPosition?
    /// The latest request, until the player is closed or the session ends.
    private var requested: NativePlaybackRequest?
    /// The attempt being admitted (ticket, stream, start seek), if any.
    private var loading: UUID?
    /// A transport failure while `loading`: `play` reports it, nothing is loaded.
    private var admissionFailure: PlaybackTransportError?
    /// The loaded item played to its end and was released.
    private var ended = false
    /// The user asked the loaded item to play (Play, not Pause).
    private var playIntent = false
    /// Both engines can report the resume seek while paused, even before
    /// activation. Enable progress capture only after issuing Play to the
    /// engine. A failed later resume preserves earlier watch progress.
    private var issuedPlay = false
    /// The engine of the loaded item, and of the one being admitted.
    private var activeEngine: NativePlaybackEngine?
    private var loadingEngine: NativePlaybackEngine?
    /// The film from its launch to its end, whatever is loaded for it meanwhile.
    private var film: NativeFilm?
    /// The one opened last. What it showed about the connection holds for the next one.
    private var lastFilm: NativeFilm?
    /// Where the film that is being loaded is to begin.
    private var loadingStartMS: UInt64 = 0
    /// The most bits a second that playback may take of the viewer's mobile data. Nil: whatever the original needs.
    public var mobileDataLimit: @MainActor () -> UInt64? = { nil }
    /// Chosen by hand for this file. The next episode goes on with them.
    private var languages = FilmLanguages(audioLanguage: nil, subtitleLanguage: nil, subtitleMode: nil)
    private var languagesFile: UUID?
    /// What this account hears and reads otherwise. Nil: the server has not said.
    private var accountLanguages: PlaybackCookieTicket.Defaults?
    /// Navigation hints for this media attempt. File access is checked again on play.
    public private(set) var episodeSequence: [String]?
    public private(set) var episodeMarkers: [EpisodeMarker] = []
    /// Episodes after which only the viewer goes on.
    public private(set) var episodeStops: [String] = []
    private var seriesDialogue: String?
    /// What played to its end last, until something else is opened.
    public private(set) var playedFilm: NativePlayedFilm?
    private var excerpt: NativeExcerpt?
    /// Whether somebody may want to look back at the pictures. AVPlayer hands them over only while it is asked to.
    public var watchesPictures = false {
        didSet { if oldValue != watchesPictures { watchScreen() } }
    }
    private var screen: PrimaryScreen?
    /// The item whose tracks were chosen by those.
    private weak var chosenItem: AVPlayerItem?
    /// Since when AVPlayer has played sound without a picture.
    private var soundOnlySince: ContinuousClock.Instant?
    /// Seconds without anything new before AVPlayer is no longer believed to
    /// wait for good reason. A server that is only slow answers before that.
    var primaryPatience = 25
    private var primaryWait: Task<Void, Never>?
    /// The local decoder's latest facts, also while a request is admitted.
    private(set) var localLatest: LocalPlaybackEngine.Observation?
    private var primaryVolume: Float?

    /// A prerolled decoder can still be short of its requested start. The
    /// follower needs its real position to correct it or start a running room.
    /// Progress and Now Playing keep their confirmed-start requirement.
    public var localSynchronizationObservation: NativeMediaSession.Observation? {
        guard lifetime?.isCurrent == true, activeEngine == .local, currentMedia != nil else { return nil }
        return local.engine.synchronizationObservation
    }
    /// A local start position not yet confirmed by an observation: earlier
    /// positions are neither shown nor saved (the decoder seeks asynchronously).
    private var pendingStartUS: UInt64?
    /// A jump on its way: until the player is there its clock says the old place.
    private var jump: (from: UInt64, to: UInt64)?
    /// The start seek was issued again because the decoder played on short of it.
    private var startSeekRepeated = false
    /// Server watch progress (`NativePlaybackProgress`): written every
    /// `progressCadenceUS` of playing, as Android's playback host, and at once
    /// on pause, park, the end of the paused grace, close and the end of the file.
    var progressCadenceUS: UInt64 = 10_000_000
    private var lastProgressUS: UInt64 = 0
    private lazy var progress = NativePlaybackProgress { [writes] operation, binding in
        try writes.capture(operation, binding: binding)
    }
    private let itemEnds = NativeNotificationSubscriptions()
    private let timeline = PlaybackStartupProbe()
    private var timeStatus: NSKeyValueObservation?
    private var loadedRanges: NSKeyValueObservation?
    private let audioTracks = AVPlaybackTrackAdapter()
    private weak var inspectedItem: AVPlayerItem?
    private var inspectingAudio: Task<Void, Never>?
    private var lastSoundSample: ContinuousClock.Instant?
    private var mediaAttempt = UUID() {
        didSet {
            episodeSequence = nil
            episodeMarkers = []
            episodeStops = []
            seriesDialogue = nil
            leaveScreen()
            interruptStory()
            if let primaryVolume { player.volume = primaryVolume; self.primaryVolume = nil }
            player.defaultRate = 1
            if playback.rate != 1 { playback.rate = 1 }
            issuedPlay = false
            timeline.stop()
            cancelPrimaryObservations()
            lastSoundSample = nil
            soundOnlySince = nil
            jump = nil
            primaryWait?.cancel()
            primaryWait = nil
        }
    }
    private var cacheActivation = UUID()
    private var currentTitle = ""
    private var lastCheckpointUS: UInt64 = 0
    private var checkpointTask: Task<Void, Never>?
    private var deadlineTimer: Timer?
    private var proxyTimer: Timer?
    private var proxyConfiguration: NSDictionary?
    /// Not in the background (active or inactive). Only automatic reconnects
    /// and the paused grace depend on it; no work or permit does.
    var foreground = false
    private var stopping = false
    /// Background bookkeeping: when a loaded or parked item started being
    /// paused in the background, and the heartbeat that notices a suspension.
    var pausedSinceUS: UInt64?
    var pausedGrace: UInt64 = NativeAuthorityOwner.pausedGraceUS
    var lastBeat: HostClockSample?
    private var heartbeat: Timer?
    /// A released item still offered for Play (`NativePlaybackStop.parked`).
    private struct Parked {
        let request: NativePlaybackRequest
        let server: String
        let account: String
        let positionUS: UInt64?
        let durationUS: UInt64?
        /// It was playing when a token rotation withdrew it: load it again
        /// once the rotation completes, without waiting for Play.
        let resumes: Bool
    }
    private var parked: Parked?
    private var parkedResume: Task<Void, Never>?
    private var parkedResumeID: UUID?
    private var redial: Task<Void, Never>?
    /// The session itself is ending (`retireWork`): withdrawals while it does,
    /// such as the lifecycle driver's own stop, keep no item.
    private var endingSession = false
    /// A redial after suspension found no route. In the foreground the
    /// lifecycle's next recovery probe can dial it again, even if the OS
    /// never announces a new path.
    private var redialPending = false
    // Session publication: identity, typed-state inputs and product traffic.
    let identity: NativeClientIdentity
    let traffic: NativeSessionTraffic
    let writes: NativeWrites
    var pendingServerChoice: OpId?
    private var lifecycleView: ConnectionView?
    private var boundAuthority: Authority?
    private var failure: NativeSessionFailure?
    private var routing: UUID?
    private var authenticating: UUID?
    private var signingOut: UUID?
    private var connectAttempt: UUID?
    private var signedOut = false
    private struct Selection: Codable, SensitiveSessionValue {
        let input: String
        let server: String
        var account: String?
        // Optional for selections saved before editable names.
        var deviceName: String?
        var pin: NativePINProfile?
        var enrollment: NativeEnrollmentReceipt?
    }

    public var proposedDeviceName: String {
        selected?.deviceName.flatMap(NativeClientIdentity.displayName) ?? identity.deviceName
    }
    /// A local PIN option only for this selection and device. Sign-out ends
    /// all authority. The next use still needs a fresh challenge from the server.
    public var pinProfile: NativePINProfile? {
        guard let profile = selected?.pin, deviceID == nil || profile.deviceID == deviceID,
              selected?.account == nil || selected?.account == profile.account.deviceWireID else { return nil }
        return profile
    }

    public func forgetPIN(_ profile: NativePINProfile) throws {
        guard profile == pinProfile else { throw NativePINFailure.stale }
        var updated = selected
        updated?.pin = nil
        try store.replace(JSONEncoder().encode(updated), for: identity.selectionKey)
        selected = updated
        notify()
    }

    func savePIN(_ profile: NativePINProfile, grant: NativeDeviceGrant) throws {
        try requireDeviceGrant(grant)
        var updated = selected
        updated?.pin = profile
        try store.replace(JSONEncoder().encode(updated), for: identity.selectionKey)
        selected = updated
        notify()
    }

    func deviceSigner(server: String) -> DeviceSigningIdentity {
        DeviceSigningIdentity(store: store, serverIdentity: server)
    }

    var enrollmentReceipt: NativeEnrollmentReceipt? { selected?.enrollment }

    func saveEnrollmentReceipt(_ receipt: NativeEnrollmentReceipt?, grant: NativeDeviceGrant) throws {
        try requireDeviceGrant(grant)
        var updated = selected
        updated?.enrollment = receipt
        try store.replace(JSONEncoder().encode(updated), for: identity.selectionKey)
        selected = updated
    }

    private struct Checkpoint: Codable {
        let positionMS: UInt64
        let durationMS: UInt64?
    }
    private lazy var boundary = NativeAuthorityBoundary(
        invalidateTransport: { [weak self] in self?.transport.invalidate() },
        clearMedia: { [weak self] in
            self?.local.invalidate()
            self?.media.clearPresentation()
        },
        retireRoute: { [weak self] in self?.connection.invalidate() }
    )
    private let audioSession: any NativeAudioSessionPort
    private lazy var media = NativeMediaSession(player: player, audio: audioSession,
        command: { [weak self] command in self?.mediaCommand(command) },
        observation: { [weak self] value in self?.observed(value) })
    private lazy var lifecycle = ApplicationLifecycle(
        revoke: { [weak self] in self?.revoke() }, // only when the owner stops
        sink: { [weak self] event in self?.applicationEvent(event) })
    private(set) lazy var network = NetworkPathObserver { [weak self] change in self?.networkChanged(change) }
    /// Those of `network` that films know of.
    private var moves = 0

    public convenience init(store: any SecretStore = KeychainSecretStore(service: "app.ferrex.engineering"),
                            cacheDirectory: URL, player: AVPlayer = AVPlayer()) {
        self.init(store: store, cacheDirectory: cacheDirectory, player: player,
                  connection: DirectConnectionHost(), platformEvents: true)
    }
    /// The product composition: the app's own Keychain service, selection key,
    /// device name and recovery capabilities.
    public convenience init(identity: NativeClientIdentity, cacheDirectory: URL, player: AVPlayer = AVPlayer()) {
        self.init(store: KeychainSecretStore(service: identity.keychainService), cacheDirectory: cacheDirectory,
                  player: player, connection: DirectConnectionHost(), platformEvents: true, identity: identity,
                  removalDirectory: URL.applicationSupportDirectory.appending(path: "Ferrex/SessionRemoval-v1", directoryHint: .isDirectory))
    }
    init(store: any SecretStore, cacheDirectory: URL, player: AVPlayer,
         connection: any NativeConnectionPort, platformEvents: Bool, identity: NativeClientIdentity = .engineering,
         removalDirectory: URL? = nil,
         audioSession: any NativeAudioSessionPort = SystemAudioSession(), journalDirectory: URL? = nil) {
        self.audioSession = audioSession
        self.identity = identity
        self.session = NativeSession()
        self.playback = NativePlaybackState()
        self.traffic = NativeSessionTraffic()
        let base = platformEvents ? URL.applicationSupportDirectory : cacheDirectory
        self.writes = NativeWrites(directory: journalDirectory ?? base.appendingPathComponent("FerrexWrites", isDirectory: true))
        self.connection = connection
        self.platformEvents = platformEvents
        self.store = store
        self.vault = SessionVault(store: store, removalDirectory: removalDirectory)
        self.cache = ScopedContentCache(directory: cacheDirectory)
        self.player = player
        self.transport = CookiePlaybackTransport(player: player)
        self.local = LocalPlaybackTransport(engine: LocalPlaybackEngine())
        self.writes.owner = self
        connection.beforeInvalidate = { [weak self] in self?.revoke(retireConnection: false) }
        transport.onAuthorityLoss = { [weak self] error in self?.primaryLost(error) }
        transport.onItemReady = { [weak self] in self?.primaryReady() }
        transport.onItemInstalled = { [weak self] in self?.primaryItemInstalled() }
        timeline.onReadiness = { [weak self] value in self?.playback.readiness = value }
        timeStatus = player.observe(\.timeControlStatus, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self, self.activeEngine == .primary, self.lifetime?.isCurrent == true else { return }
                self.observePrimaryWait()
            }
        }
        local.onAuthorityLoss = { [weak self] error in self?.localLost(error) }
        local.engine.onObservation = { [weak self] value in self?.localObserved(value) }
        local.engine.onPictureCommand = { [weak self] command in
            guard let self, self.activeEngine == .local, self.currentMedia != nil,
                  self.lifetime?.isCurrent == true, self.media.routeUserCommand == nil else { return }
            self.media.perform(command)
        }
        // Only the end of the item that is loaded now is the end of playback; a
        // timer reaching the duration is not.
        itemEnds.append(NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification,
                                                               object: nil, queue: .main) { [weak self] notification in
            guard let item = notification.object as? AVPlayerItem else { return }
            let ended = ObjectIdentifier(item)
            MainActor.assumeIsolated { self?.itemEnded(ended) }
        })
        // The media session's own lease timer: the same withdrawal as the owner's.
        media.beforeRevoke = { [weak self] in self?.revoke(retireConnection: false) }
        media.onMediaServicesReset = { [weak self] in self?.park() }
        media.onAudioChange = { [weak self] event in self?.sampleSound(event) }
        media.onExcerptInterruption = { [weak self] in self?.endExcerpt() }
    }

    private func restoreSelection() throws {
        if let bytes = try store.read(identity.selectionKey) {
            selected = try JSONDecoder().decode(Selection?.self, from: bytes)
        } else { selected = nil }
    }
    private func reloadAndRecover() {
        guard signingOut != operation else { return }
        if failure == .backgrounded || failure == .secureStorageUnavailable { failure = nil }
        do { try restoreSelection(); notify(); recover() }
        catch { revoke(); fail(.secureStorageUnavailable) }
    }
    public func start() throws {
        try media.start(observeSystemEvents: platformEvents)
        guard platformEvents else { try restoreAndPublish(); foreground = true; return }
        // Install protected-data observers before a Keychain read that can fail.
        // A locked startup must still receive the later recovery signal.
        proxyConfiguration = PlaybackCookieLease.systemProxyConfiguration()
        proxyTimer?.invalidate()
        proxyTimer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.foreground || self.currentMedia != nil else { return }
                let configuration = PlaybackCookieLease.systemProxyConfiguration()
                let unchanged = self.proxyConfiguration?.isEqual(configuration) ?? (configuration == nil)
                guard !unchanged else { return }
                self.proxyConfiguration = configuration
                self.proxyChanged(enabled: !PlaybackCookieLease.systemProxyIsDisabled())
            }
        }
        network.start()
        lifecycle.start()
        try restoreAndPublish()
    }
    /// A cold launch shows the remembered server (`.idle`) or the storage
    /// failure at once, before any foreground or network signal arrives.
    private func restoreAndPublish() throws {
        do { try restoreSelection() }
        catch {
            fail(.secureStorageUnavailable)
            throw error
        }
        notify()
    }
    public func stop() {
        guard !stopping else { return }
        stopping = true
        lifecycle.stop()
        network.stop()
        proxyTimer?.invalidate()
        proxyTimer = nil
        stopHeartbeat()
        retireWork()
        media.stop()
        stopping = false
    }
    private func notify(_ text: String? = nil) {
        if let text { engineeringNote = text }
        publishSession()
        publishPlayback()
        onChange?()
    }
    private func fail(_ reason: NativeSessionFailure) {
        failure = reason
        notify()
    }

    /// Rust is Ready and this owner bound native permits to that grant.
    var nativelyVerified: Bool {
        guard case .ready(let shared, _)? = lifecycleView?.state else { return false }
        return authority == shared && lifetime?.isCurrent == true
    }

    /// The fence product requests and sockets carry (see NativeSessionGeneration).
    var sessionGeneration: NativeSessionGeneration? {
        boundAuthority.map { NativeSessionGeneration(operation: operation, server: $0.server, account: $0.account, epoch: $0.epoch) }
    }

    /// One funnel for every transition: recompute the typed state, then fence
    /// product traffic sent under a session that is no longer current.
    private func publishSession() {
        let next = projectedState()
        if session.state != next { session.state = next }
        if session.view != lifecycleView { session.view = lifecycleView }
        traffic.retire(keeping: sessionGeneration)
        writes.followSession()
    }

    private func projectedState() -> NativeSessionState {
        if let failure { return .failed(failure) }
        if let selection = selected, authenticating == operation { return .authenticating(server: selection.server) }
        if routing == operation { return .connecting(server: nil) }
        guard driver != nil, let view = lifecycleView else {
            guard let selection = selected else { return .noServer(nil) }
            return signedOut ? .signedOut(server: selection.server, reason: .signedOut) : .idle(server: selection.server)
        }
        switch view.state {
        case .noServer(let reason): return .noServer(reason)
        case .connecting(let server): return .connecting(server: server)
        case .signedOut(let server, let reason): return .signedOut(server: server, reason: reason)
        case .ready(let shared, let snapshot):
            // Ready only once native permits exist; until then it is still connecting.
            guard authority == shared, lifetime?.isCurrent == true, cachePermit != nil, let deviceID,
                  let login = credential, login.account == shared.account else {
                return .connecting(server: shared.server)
            }
            return .ready(NativeSessionIdentity(authority: shared, access: snapshot, deviceID: deviceID,
                                                deviceSessionID: login.deviceSession, loginGeneration: login.loginGeneration,
                                                scope: login.scope))
        case .unavailable(let server, _, let cached, let cause, _, let retry):
            return .failed(.unavailable(server: server, cause: cause, cachedContent: cached, retryAtUS: retry))
        case .loginExpired(let server): return .expired(server: server)
        case .accessRejected(let server, let refusal): return .failed(.accessRejected(server: server, refusal: refusal))
        case .clockMismatch(let server): return .failed(.clockMismatch(server: server))
        }
    }

    /// The authority Rust keeps controllers bound to, including while it recovers.
    private static func bound(_ state: ConnectionState) -> Authority? {
        switch state {
        case .ready(let shared, _): return shared
        case .unavailable(_, let shared, _, _, _, _): return shared
        default: return nil
        }
    }

    /// What a failed connect publishes; nil for superseded or cancelled attempts.
    private static func connectFailure(_ error: any Error) -> NativeSessionFailure? {
        switch error {
        case DirectConnectionHost.Failure.refused(let reason): return .connection(reason)
        case DirectConnectionHost.Failure.unavailable: return .connection(.unreachable)
        case is ConnectError: return .connection(DirectConnectionHost.classify(error))
        case is SecretStoreError, is SessionVault.Failure: return .secureStorageUnavailable
        default: return nil
        }
    }

    /// A path hint or foreground transition cannot correct a refused pin
    /// or address. Keep that failure visible until an explicit selection.
    private static func needsSelection(_ failure: NativeSessionFailure?) -> Bool {
        guard case .connection(let reason)? = failure else { return false }
        return reason == .identityMismatch || reason == .invalidAddress || reason == .insecureAddress
    }

    /// A refresh withdraws media under the old token, but the shared lifecycle
    /// stays Ready on the same grant: reinstate native permits at once rather
    /// than at the next verification, so replayed requests can proceed.
    private func restoreAfterRotation() {
        if authority == nil, let deadline = verifiedDeadline,
           case .ready(let shared, let snapshot)? = lifecycleView?.state {
            activate(shared, access: snapshot, deadline: deadline)
        }
        notify()
    }
    /// Every authority loss first removes permits, then cancels transports, then
    /// clears both engine surfaces, and only then may retire the secret route.
    public func revoke() { retireWork() }

    /// Withdraw native resources while Rust continues an explicitly admitted
    /// connection transition. Platform/media failures use public revoke(), which
    /// also fences all pending shared-effect completions and retires the route.
    ///
    /// A loaded item outlives a withdrawal the session survives (a token
    /// rotation, a lapsed lease the lifecycle renews, a re-verification): it is
    /// kept, parked at its position, and Play loads it again once permits are
    /// bound again. `keepingItem` is false when the session itself ends.
    private func revoke(retireConnection: Bool, keepingItem: Bool = true) {
        stopBroadcast()
        endExcerpt()
        if savedMediaLogin == nil || !keepingItem || endingSession { releaseCatalogMedia() }
        let interrupted = keepingItem && !endingSession ? interruptedItem() : nil
        if interrupted != nil { reportProgress() }
        lifetime?.revoke()
        mediaAttempt = UUID()
        cacheActivation = UUID()
        lifetime = nil
        cachePermit = nil
        checkpointTask?.cancel()
        checkpointTask = nil
        authority = nil
        access = nil
        currentMedia = nil
        currentRequest = nil
        activeEngine = nil
        loading = nil
        loadingEngine = nil
        pendingStartUS = nil
        playIntent = false
        observation = nil
        items = []
        deadlineTimer?.invalidate()
        deadlineTimer = nil
        boundary.revoke(retireConnection: retireConnection)
        if let interrupted {
            parked = interrupted
            playbackStop = .parked
        }
        notify("Playback authority unavailable")
    }
    /// The loaded item as a parked one, for a withdrawal the session outlives.
    /// So is a film that is being loaded again.
    private func interruptedItem() -> Parked? {
        let again = currentMedia == nil && loading != nil && film?.played == true
        guard let request = again ? requested : currentRequest, let selection = selected,
              let account = selection.account else { return nil }
        return Parked(request: request, server: selection.server, account: account,
                      positionUS: again ? request.startMS * 1000 : placeUS,
                      durationUS: observation?.durationUS, resumes: again || playIntent)
    }
    private func retireWork() {
        endingSession = true
        defer { endingSession = false }
        operation = UUID()
        deviceID = nil
        endPlaybackSession()
        routeTask?.cancel()
        routeTask = nil
        for task in tasks.values { task.cancel() }
        tasks.removeAll()
        driver?.stop()
        driver = nil
        lifecycleView = nil
        boundAuthority = nil
        pendingServerChoice = nil
        authenticating = nil
        signingOut = nil
        verifiedDeadline = nil
        revoke(retireConnection: true, keepingItem: false)
    }
    /// Ends what belongs to the playback of a session that is ending.
    private func endPlaybackSession() {
        interruptStory()
        reportProgress(.stop)
        progress.reset()
        writes.pump.bind(nil)
        parked = nil
        endFilm()
        lastFilm = nil
        playedFilm = nil
        languages = FilmLanguages(audioLanguage: nil, subtitleLanguage: nil, subtitleMode: nil)
        languagesFile = nil
        playbackStop = nil
        requested = nil
        ended = false
        pausedSinceUS = nil
        parkedResume?.cancel()
        parkedResume = nil
        parkedResumeID = nil
        redial?.cancel()
        redial = nil
        redialPending = false
    }

    /// App state is a hint for what may be released, never a loss of authority.
    func applicationEvent(_ event: ApplicationLifecycle.Event) {
        switch event {
        case .resumed:
            wake() // a suspension is noticed while still marked as background
            foreground = true
            watchScreen()
            stopHeartbeat()
            writes.pump.wake()
            pausedSinceUS = nil
            redialIfPending()
            if let driver {
                if failure == .backgrounded { failure = nil }
                driver.lifecycle(event)
                notify()
            } else {
                reloadAndRecover()
            }
        case .backgrounded:
            interruptStory()
            stopBroadcast()
            endExcerpt()
            reportProgress()
            foreground = false
            watchScreen()
            startHeartbeat()
            notePlayback()
        case .protectedDataAvailable:
            writes.pump.wake()
            if driver == nil, foreground, failure == .secureStorageUnavailable { reloadAndRecover() }
        case .protectedDataUnavailable:
            break // the lock screen keeps playing; storage failures surface where they happen
        }
    }

    private func startHeartbeat() {
        lastBeat = HostClock.sample()
        heartbeat?.invalidate()
        let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.wake() }
        }
        timer.tolerance = 0.5
        RunLoop.main.add(timer, forMode: .common)
        heartbeat = timer
    }
    private func stopHeartbeat() {
        heartbeat?.invalidate()
        heartbeat = nil
        lastBeat = nil
    }

    /// A background wake point: the heartbeat, a remote command or the return
    /// to the foreground. Timers and sleeps do not advance while the process is
    /// suspended, so a suspension and the end of the paused grace are both
    /// judged here, on the suspend-inclusive clock.
    func wake() {
        guard !foreground, let last = lastBeat else { return }
        let now = HostClock.sample()
        lastBeat = now
        if now.continuousUS > last.continuousUS + Self.suspensionGapUS {
            resumedFromSuspension(sleptUS: now.suspendedUS(since: last))
        }
        if let since = pausedSinceUS, now.continuousUS >= since + pausedGrace { endPausedGrace() }
    }

    /// The process was suspended (nothing was playing). A loaded item's grant
    /// may have lapsed and its route may be gone, so it is parked: released and
    /// still offered for Play. A direct route's loopback listener may have
    /// been reclaimed, so it is dialed again. Either way the lifecycle hears of
    /// the wake and verifies access again if it is due.
    private func resumedFromSuspension(sleptUS: UInt64) {
        if currentMedia != nil { park() }
        if connection.profile?.direct == true || redialPending { redialRoute() }
        else { driver?.lifecycle(.resumed(sample: HostClock.sample(), sleptUS: sleptUS)) }
    }

    /// The paused grace runs while the app is in the background with an item
    /// loaded or parked and nothing playing.
    private func notePlayback() {
        guard !foreground, currentMedia != nil || parked != nil else {
            pausedSinceUS = nil
            return
        }
        if observation?.playing == true { pausedSinceUS = nil }
        else if pausedSinceUS == nil { pausedSinceUS = HostClock.sample().continuousUS }
    }

    private func endPausedGrace() {
        pausedSinceUS = nil
        if currentMedia != nil {
            checkpoint()
            mediaStopped(.pausedTooLong)
        } else if parked != nil {
            reportProgress(.stop)
            parked = nil
            endFilm()
            media.clearPresentation()
            playbackStop = .pausedTooLong
            notify("Paused too long in the background; the item was released")
        }
    }

    /// Release the loaded item but keep offering it, paused, on the lock screen:
    /// Play loads it again at its position.
    private func park() {
        guard currentMedia != nil, let request = currentRequest,
              let selection = selected, let account = selection.account else {
            mediaStopped(.grantLapsed)
            return
        }
        reportProgress()
        let position = placeUS
        let duration = observation?.durationUS
        mediaAttempt = UUID()
        transport.invalidate()
        local.invalidate()
        media.park(positionUS: position, durationUS: duration)
        currentMedia = nil
        currentRequest = nil
        activeEngine = nil
        pendingStartUS = nil
        playIntent = false
        observation = nil
        parked = Parked(request: request, server: selection.server, account: account, positionUS: position,
                        durationUS: duration, resumes: false)
        playbackStop = .parked
        notePlayback()
        notify("Playback parked; Play loads it again")
    }

    /// Play on a parked item: load its request again at the parked position
    /// once the session is usable (a redial after a suspension finishes first).
    private func resumeParked() {
        guard let parked, parkedResume == nil else { return }
        guard selected?.server == parked.server, selected?.account == parked.account else {
            self.parked = nil
            media.clearPresentation()
            return
        }
        let expected = operation
        let id = UUID()
        parkedResumeID = id
        parkedResume = Task { @MainActor [weak self] in
            _ = await self?.redial?.value
            let deadline = ContinuousClock.now.advanced(by: .seconds(15))
            while let self, self.operation == expected, !self.canBrowse || self.verifiedDeadline == nil,
                  ContinuousClock.now < deadline, !Task.isCancelled {
                await self.traffic.wait(until: deadline)
            }
            guard let self else { return }
            defer {
                if self.parkedResumeID == id {
                    self.parkedResume = nil
                    self.parkedResumeID = nil
                }
            }
            guard !Task.isCancelled, self.operation == expected, self.parked?.request == parked.request,
                  let shared = self.authority, shared.server == parked.server, shared.account == parked.account
            else { return }
            guard shared.epoch == parked.request.authority.epoch else {
                // Access changed since it was parked (a new epoch): another
                // session never loads it.
                self.dropParked()
                self.notify("Access changed; the parked item was released")
                return
            }
            // The same session; it may have been verified again since (a
            // library scan's new corpus revision).
            var request = parked.request
            request.authority = shared
            if let position = parked.positionUS { request.startMS = position / 1000 }
            do { try await self.load(request, continuing: true) }
            catch PlaybackTransportError.staleAuthority {
                return // superseded by another play, or the session changed
            } catch {
                guard self.operation == expected, self.currentMedia == nil,
                      self.parked?.request == parked.request else { return }
                // It could not be loaded again: release it and say so.
                self.reportProgress(.stop)
                self.parked = nil
                self.media.clearPresentation()
                self.playbackStop = .grantLapsed
                self.notify("Could not load the item again")
            }
        }
    }

    /// Releases a parked item that may not be loaded again: it is no longer
    /// offered, and the stop says it could not be offered again.
    private func dropParked() {
        progress.reset()
        parked = nil
        endFilm()
        media.clearPresentation()
        if playbackStop == .parked { playbackStop = .grantLapsed }
    }

    private func redialIfPending() {
        if redialPending { redialRoute() }
    }
    /// Dial the direct bridge again after a suspension: iOS may reclaim a
    /// suspended app's listening sockets, and the bridge's loopback listener is
    /// one. The lifecycle, its session and its grant are kept; native permits
    /// are bound again to the new route, and a parked item is offered again.
    private func redialRoute() {
        guard signingOut != operation, redial == nil, let selection = selected else { return }
        let expected = operation
        let connection = self.connection
        redial = Task { @MainActor [weak self] in
            let profile: ConnectionProfile
            do { profile = try await connection.reconnect(input: selection.input) }
            catch {
                guard let self, self.operation == expected, !Task.isCancelled else { return }
                self.redial = nil
                if let reason = Self.connectFailure(error), Self.needsSelection(reason) {
                    self.revoke()
                    self.fail(reason)
                    return
                }
                self.redialPending = true
                // A zero-sleep resume while Ready may only focus the window.
                // Report the failed dial so the lifecycle can start backoff.
                // Never reset backoff on another failed recovery probe.
                if case .ready(let shared, _)? = self.lifecycleView?.state {
                    self.driver?.send(.unreachable(epoch: shared.epoch))
                }
                return
            }
            guard let self, self.operation == expected else { return }
            self.redial = nil
            self.redialPending = false
            guard profile.identity == selection.server else {
                self.revoke() // another server answered this address: authority loss
                self.fail(.connection(.identityMismatch))
                return
            }
            if self.authority == nil, let deadline = self.verifiedDeadline,
               case .ready(let shared, let snapshot)? = self.lifecycleView?.state {
                self.activate(shared, access: snapshot, deadline: deadline)
            }
            self.driver?.lifecycle(.resumed(sample: HostClock.sample(), sleptUS: 0))
            self.notify()
        }
    }

    /// The direct route's loopback media address must never reach a system
    /// proxy, and AVPlayer cannot bypass one per asset; the route's own
    /// requests never use one (its session disables proxies). So a proxy that
    /// appears while direct media is loaded stops that media alone (fail
    /// closed); the session, route and caches stay. An HTTPS route is not
    /// affected: its media goes to the server over TLS, never to a loopback
    /// capability.
    func proxyChanged(enabled: Bool) {
        guard enabled, connection.profile?.direct == true else { return }
        stopBroadcast()
        endExcerpt()
        if currentMedia != nil { mediaStopped(.proxyIsolation) }
    }

    /// A path update is a hint, as on Android: nothing is torn down. The route
    /// keeps its address and its requests wait for connectivity; an unanswered
    /// one is reported to the lifecycle, which shows its own outage and retries.
    /// A usable path recovers that outage at once, or, with no lifecycle
    /// running, reconnects a foreground owner.
    func networkChanged(_ change: NetworkPathObserver.Change) {
        if network.moves != moves {
            moves = network.moves
            lastFilm?.moved()
        }
        guard !Self.needsSelection(failure) else { return }
        switch change {
        case .changed:
            connection.networkChanged()
            guard signingOut != operation else { return }
            writes.pump.wake()
            if failure == .networkUnavailable || failure == .localNetworkDenied {
                failure = nil
                notify()
            }
            redialIfPending()
            if let driver { driver.network(change) }
            else if routing != operation, authenticating != operation { recover() }
        case .unavailable, .localNetworkDenied:
            // Over a running lifecycle, or while dialing, this is only a hint.
            guard driver == nil, routing != operation, signingOut != operation else { return }
            fail(change == .unavailable ? .networkUnavailable : .localNetworkDenied)
        }
    }

    /// Somebody waits for the server. The lifecycle finds out now whether it is
    /// back, and not when its next check is due. A healthy session is left alone.
    public func lookForServer() { driver?.send(.networkAvailable) }

    /// The chosen item stopped with the session's authority intact (its grant
    /// lapsed or could not be renewed, or the stream failed): release the item
    /// alone and keep the session, route and caches. Its last checkpoint stays,
    /// so playing it again resumes there.
    func mediaStopped(_ reason: NativePlaybackStop) {
        if currentMedia != nil { reportProgress(.stop) }
        if case .refused = reason { playback.offer = film?.offer }
        endFilm()
        mediaAttempt = UUID()
        transport.invalidate()
        local.invalidate()
        media.clearPresentation()
        let hadMedia = currentMedia != nil
        currentMedia = nil
        currentRequest = nil
        activeEngine = nil
        loading = nil
        loadingEngine = nil
        pendingStartUS = nil
        playIntent = false
        observation = nil
        if hadMedia { playbackStop = reason }
        notify(hadMedia ? "Playback stopped; the session is still ready" : nil)
    }

    /// The primary transport stopped on its own. While a request is still
    /// being admitted, `load` deals with it.
    private func primaryLost(_ error: PlaybackTransportError) {
        if currentMedia == nil, loading != nil {
            admissionFailure = error
            return
        }
        guard activeEngine == .primary else { return }
        guard error == .streamFailed else { return grantLost(.primary) }
        reportPlayerFailure(.primary)
        recover(.primary)
    }

    /// The access to the item ran out before the server renewed it. A film
    /// that plays is asked for again, as after any other loss. One that is
    /// paused, or whose app was suspended meanwhile, waits for Play.
    private func grantLost(_ engine: NativePlaybackEngine) {
        wake()
        guard activeEngine == engine else { return } // parked by now
        if playIntent { recover(engine, .network) } else { park() }
    }

    /// The loaded item gave up. The server may have another form of the film,
    /// or the same again: go on where it stopped. The session is untouched;
    /// only a newer play or a close supersedes it. Without a `trouble` AVPlayer
    /// stopped, and the server has to say why.
    private func recover(_ engine: NativePlaybackEngine, _ trouble: FilmTrouble? = nil, at positionUS: UInt64? = nil) {
        guard var request = currentRequest else { return }
        if let position = positionUS ?? placeUS { request.startMS = position / 1000 }
        let tap = timeline.origin
        let rate = playback.rate
        let attempt = UUID()
        timeline.stop(.failed)
        mediaAttempt = attempt
        transport.invalidate()
        local.invalidate()
        // The lock screen keeps the place too.
        media.park(positionUS: request.startMS * 1000, durationUS: observation?.durationUS)
        currentMedia = nil
        currentRequest = nil
        activeEngine = nil
        pendingStartUS = nil
        requested = request
        loading = attempt
        loadingEngine = nil
        notify("The player gave up on this file; asking the server again")
        let expected = operation
        Task { @MainActor [weak self] in
            guard let self, self.operation == expected, self.mediaAttempt == attempt else { return }
            do {
                let cause = if let trouble { trouble } else { await self.primaryTrouble() }
                guard self.mediaAttempt == attempt else { return }
                try await self.reopen(request, cause, engine, attempt: attempt, continuing: true, tap: tap)
                self.setPlaybackRate(rate)
            } catch {
                guard self.operation == expected else { return }
                // `load` refused before it admitted anything (its grant lapsed
                // or was replaced): this attempt is over either way.
                if self.loading == attempt {
                    self.loading = nil
                    self.loadingEngine = nil
                }
                self.notLoadedAgain(request)
            }
        }
    }

    /// A film that played cannot go on, unless `load` has said why it refused
    /// the file, or a newer play or a close superseded it.
    private func notLoadedAgain(_ request: NativePlaybackRequest) {
        if loading == nil, currentMedia == nil, playbackStop == nil, requested?.file == request.file {
            reportProgress(.stop)
            playbackStop = .streamFailed
        }
        notify()
    }

    /// Loads the film again after `engine` gave up on it, in whatever form the
    /// server has left. Its place and its pause stay as they are.
    private func reopen(_ request: NativePlaybackRequest, _ trouble: FilmTrouble, _ engine: NativePlaybackEngine,
                        attempt: UUID, continuing: Bool, tap: PlaybackDiagnostics.Span?) async throws {
        transport.invalidate()
        local.invalidate()
        let refused: NativePlaybackEngine? = switch trouble {
        case .network, .refused: nil // Nothing is wrong with the file itself.
        case .video, .audio, .unknown: engine
        }
        // Whoever has not seen anything yet is better told than kept waiting.
        guard let pause = film?.stopped(engine, trouble, at: request.startMS), continuing || pause <= .seconds(2) else {
            throw unplayable(attempt, engine: engine, lost: refused == nil, refusal: trouble.refusal)
        }
        try await Task.sleep(for: pause)
        guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
        try await load(request, refused: refused, continuing: continuing, sameFilm: true, tap: tap)
    }

    /// AVPlayer says little about a stream that breaks. The server knows
    /// whether there still is one.
    private func primaryTrouble() async -> FilmTrouble {
        guard let (trouble, lease) = transport.refusal else { return .unknown }
        guard trouble != .video, trouble != .audio else { return trouble }
        return await streamTrouble(lease) ?? trouble
    }

    /// Why the server does not give out the stream that plays. Nil: it does,
    /// or this is no stream.
    private func streamTrouble(_ lease: PlaybackCookieLease? = nil) async -> FilmTrouble? {
        guard film?.start.stream != nil, let lease = lease ?? transport.lease else { return nil }
        guard let (_, answer) = try? await lease.fetch(limit: 1 << 20) else { return .network }
        if (200..<300).contains(answer.statusCode) { return nil }
        return .refused(status: UInt16(clamping: answer.statusCode), mediaError: answer.value(forHTTPHeaderField: "X-Media-Error"))
    }

    /// What the server would have this device play from here on. A server that
    /// does not answer in time is as good as none. An answer that comes after
    /// another question, which knows all that this one did, or after the film
    /// changes nothing.
    private func ask(_ film: NativeFilm, at positionMS: UInt64) async throws -> FilmAnswer {
        let request = try film.request(wantedLanguages, at: positionMS)
        let question = UUID()
        film.question = question
        let sent = Task { @MainActor in try await self.send(request) }
        let limit = Task {
            try await Task.sleep(for: .seconds(10))
            sent.cancel()
        }
        defer { limit.cancel() }
        let response = await withTaskCancellationHandler { try? await sent.value } onCancel: { sent.cancel() }
        guard self.film === film else {
            // The server is at work on what nobody will see.
            if response != nil {
                _ = film.answered(response)
                close(film)
            }
            throw PlaybackTransportError.staleAuthority
        }
        guard film.question == question else { throw PlaybackTransportError.staleAuthority }
        film.question = nil
        try Task.checkCancellation()
        return film.answered(response)
    }

    /// Carry the device's explicit accessibility preferences through server and local selection.
    private var wantedLanguages: FilmLanguages {
        let preferred = MAAudibleMediaCopyPreferredCharacteristics().takeRetainedValue() as? [String]
        return FilmLanguages(audioLanguage: languages.audioLanguage, subtitleLanguage: languages.subtitleLanguage,
                             subtitleMode: languages.subtitleMode ?? (UIAccessibility.isClosedCaptioningEnabled ? .on : nil),
                             preferAudioDescription: preferred?.contains(MAMediaCharacteristicDescribesVideoForAccessibility as String) == true)
    }

    /// The viewer is done with the film.
    private func endFilm() {
        guard let ending = film else { return }
        film = nil
        close(ending)
    }

    /// The server need not find out by itself.
    private func close(_ film: NativeFilm) {
        guard let request = film.closing() else { return }
        Task { @MainActor [weak self] in _ = try? await self?.send(request) }
    }

    /// The local transport stopped on its own: while admitting, `play`
    /// reports it; afterwards the decoder refused the stream, its bytes could
    /// not be read, or its grant lapsed.
    private func localLost(_ error: PlaybackTransportError) {
        if currentMedia == nil, loading != nil {
            admissionFailure = error
            return
        }
        guard activeEngine == .local else { return }
        switch error {
        case .streamFailed:
            reportPlayerFailure(.local)
            recover(.local, .unknown)
        case .ticketUnavailable:
            // The bytes could not be read (no answer, a timeout, an error
            // answer): a lost stream, never a verdict on the file.
            recover(.local, .network)
        default:
            grantLost(.local)
        }
    }

    /// The local decoder's facts, forwarded as the media session's observation
    /// once the item is loaded and its start position confirmed.
    private func localObserved(_ value: LocalPlaybackEngine.Observation) {
        localLatest = value
        guard lifetime?.isCurrent == true else { return }
        // A display count may be available before admission. Keep the
        // existing start-position and progress gates on every other fact.
        timeline.observedLocalPictures(value.hasStatistics ? value.displayedPictures : nil)
        guard activeEngine == .local, currentMedia != nil else { return }
        timeline.observedLocal(seconds: Double(value.positionUS) / 1_000_000)
        if value.ended {
            mediaEnded()
            return
        }
        let sample = NativeMediaSession.Observation(
            positionUS: value.positionUS, durationUS: value.durationUS, playing: value.playing,
            rate: value.playing ? Double(local.engine.rate) : 0, observedAtContinuousUS: HostClock.sample().continuousUS)
        if let start = pendingStartUS {
            guard value.positionUS + 1_500_000 >= start else {
                // The start seek has not landed. A decoder that plays on from
                // short of it took no seek while paused: ask once more.
                if value.playing, value.positionUS > 1_000_000, !startSeekRepeated {
                    startSeekRepeated = true
                    try? local.engine.seek(seconds: Double(start) / 1_000_000)
                }
                return
            }
            pendingStartUS = nil
        }
        if value.playing, value.displayedPictures > 0 { film?.played = true }
        media.observeLocalDecoder(sample)
    }

    /// The loaded AVPlayer item played to its end. A renewal's replacement
    /// item never ends playback by itself.
    private func itemEnded(_ item: ObjectIdentifier) {
        guard activeEngine == .primary, let current = player.currentItem, ObjectIdentifier(current) == item,
              !transport.replacingItem else { return }
        mediaEnded()
    }

    /// The loaded item played to its end: release it and keep the session.
    private func mediaEnded() {
        guard currentMedia != nil, lifetime?.isCurrent == true else { return }
        // The local transport can run out of bytes before the final frame.
        // The ordinary EOF writer fills in the whole duration, so consult
        // the confirmed clock first and keep channel recovery on this title.
        if currentRequest?.channelLaunchID != nil, progressSample(.heartbeat)?.shortOfChannelEnd == true {
            mediaStopped(.streamFailed)
            return
        }
        checkpoint()
        reportProgress(.eof)
        if let film, let request = currentRequest, request.channelLaunchID == nil {
            playedFilm = NativePlayedFilm(film: film, request: request, languages: wantedLanguages,
                                          account: accountLanguages, dialogue: seriesDialogue)
        }
        endFilm()
        mediaAttempt = UUID()
        transport.invalidate()
        local.invalidate()
        media.clearPresentation()
        currentMedia = nil
        currentRequest = nil
        activeEngine = nil
        pendingStartUS = nil
        playIntent = false
        observation = nil
        ended = true
        notify("Playback ended")
    }

    /// Closes the player: the loaded or parked item is released after a last
    /// checkpoint, and the session, its route and caches stay.
    public func stopPlayback() {
        stopBroadcast()
        endExcerpt()
        releaseCatalogMedia()
        checkpoint()
        reportProgress(.stop)
        endFilm()
        parkedResume?.cancel()
        parkedResume = nil
        parkedResumeID = nil
        mediaAttempt = UUID()
        transport.invalidate()
        local.invalidate()
        media.clearPresentation()
        currentMedia = nil
        currentRequest = nil
        activeEngine = nil
        pendingStartUS = nil
        requested = nil
        loading = nil
        loadingEngine = nil
        playIntent = false
        observation = nil
        parked = nil
        playbackStop = nil
        ended = false
        pausedSinceUS = nil
        notify("Playback closed")
    }

    /// Playback can be admitted now (`NativePlaybackState.substrateReady`).
    var playbackSubstrateReady: Bool {
        canBrowse && verifiedDeadline != nil && connection.profile != nil
    }

    /// One funnel for playback: project the phase and publish what changed.
    private func publishPlayback() {
        let phase: NativePlaybackState.Phase
        if loading != nil { phase = .loading }
        else if currentMedia != nil {
            // A pause or refused activation can stop periodic callbacks.
            // The last observed rate still belongs to the previous play.
            if !playIntent { phase = .paused }
            else { phase = observation?.playing == true ? .playing : .buffering }
        } else if ended { phase = .ended }
        else if let playbackStop { phase = .stopped(playbackStop) }
        else { phase = .idle }
        if currentMedia != nil {
            if activeEngine == .local {
                timeline.waiting(phase == .buffering, playing: phase == .playing)
            } else if activeEngine == .primary { observePrimaryWait() }
        }
        if playback.phase != phase { playback.phase = phase }
        if playback.request != requested { playback.request = requested }
        let engine: NativePlaybackEngine? = currentMedia != nil ? activeEngine : (loading != nil ? loadingEngine : nil)
        if playback.engine != engine { playback.engine = engine }
        let pip = activeEngine == .local && currentMedia != nil && local.engine.pictureInPictureAvailable
        if playback.localPictureInPictureAvailable != pip { playback.localPictureInPictureAvailable = pip }
        let note = currentMedia != nil ? film?.note : nil
        if playback.note != note { playback.note = note }
        if currentMedia == nil, playback.sound != nil { playback.sound = nil }
        if playback.observation != observation { playback.observation = observation }
        let ready = playbackSubstrateReady
        if playback.substrateReady != ready { playback.substrateReady = ready }
    }
    private func recover() {
        guard !stopping, foreground, !Self.needsSelection(failure),
              let input = requestedInput ?? selected?.input else { return }
        let expected = operation
        Task { @MainActor [weak self] in
            guard let self, self.operation == expected else { return }
            do { try await self.connect(input: input, reconnecting: true) }
            catch { if !Task.isCancelled { self.notify() } } // connect published any failure
        }
    }
    private func launch(_ work: @escaping @MainActor () async throws -> Void) {
        let id = UUID()
        let expected = operation
        tasks[id] = Task { @MainActor [weak self] in
            do {
                guard let self else { return }
                try self.require(expected)
                try await work()
            }
            catch {
                if !Task.isCancelled, self?.operation == expected {
                    if error is SecretStoreError { self?.fail(.secureStorageUnavailable) } else { self?.notify() }
                }
            }
            self?.tasks[id] = nil
        }
    }
    func require(_ expected: UUID) throws {
        try Task.checkCancellation()
        guard expected == operation else { throw PlaybackTransportError.staleAuthority }
    }

    /// Restores only the selected server's account candidate. Identity failures
    /// propagate without replacing a seed or silently creating another account.
    public func reconnect() async throws {
        guard let input = requestedInput ?? selected?.input else { throw PlaybackTransportError.staleAuthority }
        try await connect(input: input, reconnecting: true)
    }
    /// Dials `input` (an HTTPS address or connection link) and starts the shared
    /// lifecycle on it. A route or storage failure is published as
    /// `.failed(...)` and thrown as that `NativeSessionFailure`; an attempt a
    /// newer one superseded throws without publishing anything.
    public func connect(input: String) async throws {
        try await connect(input: input, reconnecting: false)
    }
    private func connect(input: String, reconnecting: Bool) async throws {
        let attempt = UUID()
        connectAttempt = attempt
        do { try await connectRoute(input: input, reconnecting: reconnecting) }
        catch {
            // A late cancellation belongs to its own dial. The next server
            // may already have a route in progress.
            guard connectAttempt == attempt else { throw error }
            if let routing {
                guard routing == operation else { throw error }
                self.routing = nil
                routeTask = nil
                if Task.isCancelled {
                    connection.invalidate()
                    notify()
                    throw CancellationError()
                }
            }
            guard let reason = Self.connectFailure(error) else {
                notify()
                throw error
            }
            fail(reason)
            throw reason
        }
    }
    private func connectRoute(input: String, reconnecting: Bool) async throws {
        guard !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw DirectConnectionHost.Failure.refused(.invalidAddress) }
        requestedInput = input
        retireWork()
        failure = nil
        let expected = operation
        guard foreground else { throw PlaybackTransportError.staleAuthority }
        routing = expected
        notify()
        let previous = selected
        let connection = self.connection
        let pending = Task { @MainActor in
            if reconnecting { return try await connection.reconnect(input: input) }
            return try await connection.connect(input: input)
        }
        routeTask = pending
        let profile = try await withTaskCancellationHandler {
            try await pending.value
        } onCancel: { pending.cancel() }
        try require(expected)
        routeTask = nil
        let identity = DeviceSigningIdentity(store: store, serverIdentity: profile.identity)
        let stableID = try await identity.deviceID()
        try require(expected)
        deviceID = stableID
        let account = previous?.server == profile.identity ? previous?.account : nil
        let sameServer = previous?.server == profile.identity
        let selection = Selection(input: profile.savedEndpoint, server: profile.identity, account: account,
                                  deviceName: sameServer ? previous?.deviceName : nil,
                                  pin: sameServer && previous?.pin?.deviceID == stableID ? previous?.pin : nil,
                                  enrollment: sameServer && previous?.enrollment?.localDevice == stableID ? previous?.enrollment : nil)
        try store.replace(JSONEncoder().encode(selection), for: self.identity.selectionKey)
        selected = selection
        candidate = nil
        ticket = nil
        if let account {
            let next = await vault.begin(.init(server: profile.identity, account: account))
            try require(expected)
            ticket = next
            let restored = try await vault.restoredCandidate(for: next)
            try require(expected)
            if let restored {
                switch try NativeSessionCredential.stored(restored.bytes) {
                case .deviceBound: candidate = restored
                case .passwordOnly:
                    // A pre-device-login session can never be device-bound:
                    // retire it, and the lifecycle shows sign-in.
                    try await vault.revoke(next)
                    try require(expected)
                    ticket = nil
                    selected?.account = nil
                    try store.replace(JSONEncoder().encode(selected), for: self.identity.selectionKey)
                }
            }
        }
        // Until this point a cancelled sign-in reconnect must return to
        // the signed-out screen, where the user can try again.
        signedOut = false
        routing = nil
        let next = PresentationLifecycleDriver(invalidateNative: { [weak self] in self?.revoke(retireConnection: false) },
                                              receive: { [weak self] step in self?.receive(step) })
        driver = next
        next.lifecycle(.resumed(sample: HostClock.sample(), sleptUS: 0))
        next.send(.start(seed: UInt64.random(in: .min ... .max), capabilities: self.identity.capabilities))
    }

    /// Signs in on the connected server with a device-bound session: device
    /// login under the chosen name with this device's stable ID, as Android's
    /// phone does (the device is not remembered and no key is sent; see
    /// `rememberDevice(password:)`). After a sign-out it reconnects first. A
    /// refusal throws `NativeSignInFailure`.
    public func login(username: String, password: String, deviceName: String? = nil, code: NativeSignInCode? = nil) async throws {
        guard let name = NativeClientIdentity.displayName(deviceName ?? proposedDeviceName) else {
            throw NativeSignInFailure.invalidDeviceName
        }
        try await signIn { server, expected in
            let login = try await self.deviceLogin(username: username, password: password, code: code, server: server,
                                                   name: name, remember: false, expected: expected)
            self.selected?.deviceName = name
            return login
        }
    }

    /// Password and PIN use the same retirement, vault and verification sequence.
    func signIn(_ authenticate: @MainActor (String, UUID) async throws -> NativeSessionCredential) async throws {
        try Task.checkCancellation()
        if driver == nil, let selection = selected {
            // Sign-out retires the lifecycle. Only reconnect to this selection.
            try await connect(input: selection.input, reconnecting: true)
            guard selected?.server == selection.server else { throw NativeRequestError.stale }
        }
        operation = UUID()
        for task in tasks.values { task.cancel() }
        tasks.removeAll()
        boundAuthority = nil
        endPlaybackSession()
        revoke(retireConnection: false, keepingItem: false)
        guard let selection = selected, driver != nil else { throw PlaybackTransportError.staleAuthority }
        let expected = operation
        failure = nil
        signedOut = false
        authenticating = expected
        notify()
        defer { if authenticating == expected { authenticating = nil; notify() } }
        // End the old shared session synchronously as well as its native
        // permits. Its reverify timer must not emit old-account effects while
        // the new login is waiting on the vault or network.
        ticket = nil
        candidate = nil
        selected?.account = nil
        driver?.send(.credentialsCleared)
        try require(expected)
        try store.replace(JSONEncoder().encode(selected), for: identity.selectionKey)
        // A fresh login invalidates the previous vault generation before I/O.
        let pending = await vault.begin(.init(server: selection.server, account: "pending-login"))
        try require(expected)
        ticket = pending
        let login = try await authenticate(selection.server, expected)
        try require(expected)
        try await adopt(login, server: selection.server, expected: expected)
    }

    /// Remembers this device for TV approval, as Android's "remember this
    /// phone" does: signs the current account in again with `password`, this
    /// device's Ed25519 public key (`DeviceSigningIdentity`) and
    /// `remember_device`, so the server's enrolment and PIN endpoints accept
    /// this device session (`NativeSessionIdentity.deviceSessionID`).
    ///
    /// - The session keeps working until the server accepts: a refusal
    ///   (`NativeSignInFailure.refused`), no answer, or an answer for another
    ///   account (`.accountMismatch`) changes nothing.
    /// - An accepted login replaces the session like a sign-in: the state passes
    ///   through `.authenticating` and `.connecting` to `.ready` with a new
    ///   `authority.epoch`, and the old session's requests and sockets end.
    /// - Throws `NativeRequestError.notReady` without a ready session, and
    ///   `.stale` when the session ends or is replaced first.
    public func rememberDevice(password: String, code: NativeSignInCode? = nil) async throws {
        guard let grant = deviceGrant, !(code?.playerCode ?? password).isEmpty else { throw NativeRequestError.notReady }
        let username = try await deviceAccountName(for: grant)
        try requireDeviceGrant(grant)
        let login: NativeSessionCredential
        do {
            login = try await deviceLogin(username: username, password: password, code: code, server: grant.server,
                                          name: proposedDeviceName, remember: true, expected: grant.operation, grant: grant)
        } catch PlaybackTransportError.staleAuthority { throw NativeRequestError.stale }
        try requireDeviceGrant(grant)
        guard login.account == grant.account.deviceWireID else { throw NativeSignInFailure.accountMismatch }
        // The server has already replaced this device's sessions: end the old
        // one here as a sign-in does, then publish the new one.
        operation = UUID()
        for task in tasks.values { task.cancel() }
        tasks.removeAll()
        boundAuthority = nil
        endPlaybackSession()
        revoke(retireConnection: false, keepingItem: false)
        let expected = operation
        authenticating = expected
        notify()
        defer { if authenticating == expected { authenticating = nil; notify() } }
        ticket = nil
        candidate = nil
        driver?.send(.credentialsCleared)
        do { try await adopt(login, server: grant.server, expected: expected) }
        catch PlaybackTransportError.staleAuthority { throw NativeRequestError.stale }
    }

    /// `POST api/v1/auth/device/login` as this device: its stable ID, name,
    /// platform and app version, plus its Ed25519 public key when `remember`
    /// is set. Refusals and unusable answers throw `NativeSignInFailure`.
    private func deviceLogin(username: String, password: String, code: NativeSignInCode?, server: String, name: String, remember: Bool,
                             expected: UUID, grant: NativeDeviceGrant? = nil) async throws -> NativeSessionCredential {
        guard let device = deviceID else { throw NativeRequestError.stale }
        let key = try await deviceSigner(server: server).loginKey(for: device, remember: remember)
        try require(expected)
        if let grant { try requireDeviceGrant(grant) }
        guard deviceID == device else { throw NativeRequestError.stale }
        let body = DeviceLoginWire(
            username: code?.playerCode == nil ? username : nil, password: code?.playerCode == nil ? password : nil,
            device_info: .init(device_id: device.uuidString.lowercased(), device_name: name,
                               platform: NativeDeviceLogin.platform, app_version: identity.appVersion),
            remember_device: remember, device_public_key: key,
            device_key_alg: key == nil ? nil : NativeDeviceLogin.keyAlgorithm,
            two_factor_code: code?.localCode, oidc_code: code?.playerCode,
            expected_user_id: code?.playerCode == nil ? nil : grant?.account.deviceWireID)
        let bytes: Data
        do { bytes = try await request(NativeDeviceLogin.path, method: "POST", body: body) }
        catch DirectConnectionHost.Failure.http(let status) {
            try require(expected)
            throw NativeSignInFailure.refused(status: status)
        } catch {
            try require(expected)
            throw NativeSignInFailure.unreachable
        }
        try require(expected)
        do { return try NativeSessionCredential(deviceLogin: bytes) }
        catch { throw NativeSignInFailure.invalidResponse }
    }

    /// Stores an accepted login durably, then reports it to the lifecycle,
    /// which verifies access before the session is ready.
    private func adopt(_ login: NativeSessionCredential, server: String, expected: UUID) async throws {
        let credentials = SessionVault.Credentials(bytes: try login.encoded())
        let next = await vault.begin(.init(server: server, account: login.account))
        try require(expected)
        try await vault.publish(credentials, for: next)
        try require(expected)
        ticket = next
        candidate = credentials
        selected?.account = login.account
        if let profile = selected?.pin, profile.account.deviceWireID != login.account ||
            profile.deviceSessionID != login.deviceSession || profile.deviceID != deviceID {
            selected?.pin = nil
        }
        selected?.enrollment = nil
        try store.replace(JSONEncoder().encode(selected), for: identity.selectionKey)
        driver?.send(.signedIn(server: server, account: login.account))
    }

    /// The current login, decoded from `candidate`.
    private var credential: NativeSessionCredential? {
        candidate.flatMap { try? NativeSessionCredential($0.bytes) }
    }

    public func logout() async throws {
        let previous = ticket
        let credentials = candidate
        let logoutSelection = selected
        retireWork()
        let expected = operation
        // A foreground or network hint must not replace the one route
        // opened to revoke this login. Explicit server changes still win.
        signingOut = expected
        candidate = nil
        ticket = nil
        selected?.account = nil
        selected?.enrollment = nil
        var storageFailure: Error?
        do { if let previous { try await vault.revoke(previous) } }
        catch { storageFailure = error }
        // Cancellation can stop network work, never local sign-out.
        guard operation == expected else { throw PlaybackTransportError.staleAuthority }
        do { try store.replace(JSONEncoder().encode(selected), for: identity.selectionKey) }
        catch { storageFailure = error }

        // Best effort even with a locked Keychain. Release the revocation
        // route on every exit unless a newer operation already took over.
        var remoteFailure: Error?
        if let selection = logoutSelection, let credentials {
            do {
                try require(expected)
                let profile = try await connection.reconnect(input: selection.input)
                try require(expected)
                guard profile.identity == selection.server else { throw PlaybackTransportError.staleAuthority }
                let decoded = try NativeSessionCredential(credentials.bytes)
                _ = try await request("api/v1/auth/logout", method: "POST", headers: ["Authorization": "Bearer \(decoded.access)"])
                try require(expected)
            } catch { remoteFailure = error }
        }
        guard operation == expected else { throw PlaybackTransportError.staleAuthority }
        connection.invalidate()
        signingOut = nil
        if let storageFailure {
            fail(.secureStorageUnavailable)
            throw storageFailure
        }
        signedOut = true
        failure = nil
        notify()
        if let remoteFailure { throw remoteFailure }
    }

    private func receive(_ step: ConnectionLifecycleStep) {
        // Persist the Rust lease floor before exposing a Ready view. A failed
        // write cannot be overtaken by an independently scheduled effect.
        do {
            for effect in step.effects {
                if case .persist(let slot, let bytes) = effect {
                    guard let selected else { throw PlaybackTransportError.staleAuthority }
                    try ControllerStateStore(store: store, namespace: selected.server).write(slot: slot, bytes: Data(bytes))
                }
            }
        } catch {
            retireWork()
            fail(.secureStorageUnavailable)
            return
        }
        if let view = step.view {
            lifecycleView = view
            boundAuthority = Self.bound(view.state)
            failure = nil
            switch view.state {
            case .ready(let shared, let snapshot):
                if let deadline = verifiedDeadline {
                    activate(shared, access: snapshot, deadline: deadline)
                }
            case .unavailable(_, let shared?, true, _, _, _) where shared == authority:
                // An outage while the last grant is current: Rust keeps
                // controllers bound to it and retries by itself. Native permits
                // stay bound to that grant's lease (the deadline timer still
                // ends them), so playback and cached content continue while
                // new network actions wait for Ready.
                break
            default: revoke(retireConnection: false)
            }
            notify()
        }
        for effect in step.effects {
            switch effect {
            case .readStoredSession(let op):
                do {
                    if let selection = selected {
                        let state = ControllerStateStore(store: store, namespace: selection.server)
                        driver?.send(.restored(slot: connectionLifecycleSlot(), bytes: try state.read(slot: connectionLifecycleSlot())))
                    }
                    driver?.send(.effect(op: op, result: .storedSession(server: selected?.server,
                        account: candidate == nil ? nil : selected?.account)))
                } catch {
                    driver?.send(.effect(op: op, result: .failed(failure: .invalid)))
                }
            case .authorityChanged(let value):
                if value == nil { revoke(retireConnection: false) }
            case .authorityRestored: // Ready above carries the verified snapshot.
                session.restorations &+= 1
                notify()
            case .persist, .foregrounded: break
            case .openServerPicker(let op, let current):
                pendingServerChoice = op
                onHostRequest?(.chooseServer(current: current))
            case .openDiagnostics:
                onHostRequest?(.exportDiagnostics)
            case .clearCache(let server, let account):
                launch { try await self.cache.purge(server: server, account: account) }
                onHostRequest?(.clearCaches(server: server, account: account))
            case .quitApp: break // iOS apps cannot quit; canQuit is never advertised.
            default:
                let expected = operation
                launch { try await self.execute(effect, expected: expected) }
            }
        }
    }
    private func activate(_ shared: Authority, access snapshot: AccessSnapshot, deadline: UInt64) {
        guard let selected, shared.server == selected.server, shared.account == selected.account,
              deadline > HostClock.sample().continuousUS else { revoke(retireConnection: false); return }
        let lease: NativeResourceLifetime
        // The same session keeps its permits and its loaded item: the same
        // server, account and epoch. A library scan's new corpus revision is
        // the same session (Rust keeps the epoch), so it never rebinds them.
        if let held = authority, held.server == shared.server, held.account == shared.account,
           held.epoch == shared.epoch, let current = lifetime, current.extend(until: deadline) {
            lease = current
        } else {
            revoke(retireConnection: false)
            lease = boundary.bind(until: deadline, now: { HostClock.sample().continuousUS })
            lifetime = lease
        }
        authority = shared
        access = snapshot
        deadlineTimer?.invalidate()
        deadlineTimer = Timer.scheduledTimer(withTimeInterval: Double(deadline - min(deadline, HostClock.sample().continuousUS)) / 1_000_000,
                                             repeats: false) { [weak self, weak lease] _ in
            MainActor.assumeIsolated {
                guard let self, let lease, self.lifetime === lease, !lease.isCurrent else { return }
                self.revoke(retireConnection: false)
            }
        }
        if currentMedia != nil {
            // A renewed lease keeps the active engine's observations.
            media.authorize(title: currentTitle, validUntilContinuousUS: deadline,
                            observationSource: activeEngine == .local ? .localDecoder : .avPlayer)
        }
        else if let parked {
            if parked.server == shared.server, parked.account == shared.account,
               parked.request.authority.epoch == shared.epoch {
                // Offered again on the lock screen under the renewed lease.
                media.authorize(title: parked.request.title, validUntilContinuousUS: deadline)
                media.park(positionUS: parked.positionUS, durationUS: parked.durationUS)
            } else {
                // Another session (access changed: a new epoch) never loads it.
                dropParked()
            }
        }
        let activation = UUID()
        cacheActivation = activation
        launch {
            let permit = await self.cache.activate(scope: .init(server: shared.server, account: shared.account,
                contentAccess: "\(snapshot.serverId):\(snapshot.policyRevision)"), validUntilContinuousUS: deadline, lifetime: lease)
            try lease.requireCurrent()
            guard self.lifetime === lease, self.cacheActivation == activation else { throw PlaybackTransportError.staleAuthority }
            self.cachePermit = permit
            self.notify("Verified — browse available")
        }
    }

    private func execute(_ effect: ConnectionEffect, expected: UUID) async throws {
        try require(expected)
        var op: UInt64?
        do {
            let result: ConnectionResult
            switch effect {
            case .probeServer(let id, _, _):
                op = id
                // The first failed dial is reported while Ready. Let that
                // probe observe the missing route, then use Rust's existing
                // retry timer for subsequent dials. No idle background loop.
                if foreground, redialPending, case .unavailable? = lifecycleView?.state {
                    redialIfPending()
                }
                await redial?.value
                try require(expected)
                let status = try await request("api/v1/setup/status")
                try require(expected)
                let methods = try? JSONDecoder().decode(NativeEnvelope<NativeSignInMethods>.self, from: status)
                if let server = selected?.server, methods?.status == "success", let url = methods?.data.playerURL {
                    provider = (server, url)
                } else { provider = nil }
                result = .reachable
            case .validateSession(let id, _, _, let account):
                op = id
                await redial?.value
                try require(expected)
                let data = try await authorized("api/v1/users/me", reportFailures: false)
                let user = try JSONDecoder().decode(NativeEnvelope<CurrentUserWire>.self, from: data)
                guard user.status == "success", user.data.id == account, let ticket, let candidate else { throw PlaybackTransportError.staleAuthority }
                // Restored candidates become durable session records only after validation.
                do { _ = try await vault.credentials(for: ticket) }
                catch SessionVault.Failure.signedOut { try await vault.publish(candidate, for: ticket) }
                result = .validated(account: account)
            case .verifyAccess(let id, _, _, let account, let nonce):
                op = id
                await redial?.value
                try require(expected)
                let started = HostClock.sample().continuousUS
                let bytes = try await authorized("api/v1/users/me/content-access", reportFailures: false, headers: [
                    "x-ferrex-content-lease": "2", "x-ferrex-verification-nonce": nonce])
                try require(expected)
                let wire = try JSONDecoder().decode(NativeAccessWire.self, from: bytes)
                guard wire.status == "success" else { throw PlaybackTransportError.staleAuthority }
                if let server = credential?.pinServerID, wire.data.server_id != server.uuidString.lowercased() {
                    throw PlaybackTransportError.staleAuthority
                }
                let now = HostClock.sample()
                let verdict = validateAccessVerification(snapshot: wire.data.shared, lease: wire.sharedLease,
                    receipt: RequestReceipt(nonce: nonce, startedMonoUs: started, requiresV2: true),
                    session: SessionCheck(accountId: account, current: true),
                    now: Now(monoUs: now.continuousUS, unixMs: now.unixMS))
                verifiedDeadline = nil
                if case .accepted(let grant) = verdict, case .lease(_, let deadline) = grant { verifiedDeadline = deadline }
                result = .verified(snapshot: wire.data.shared, lease: wire.sharedLease, startedMonoUs: started)
            case .refresh(let id, _, _, _):
                op = id
                // Parent rotation revokes the old media credential even though
                // Rust correctly retains the shared account epoch.
                revoke(retireConnection: false)
                guard let ticket, let rejected = candidate else { throw PlaybackTransportError.staleAuthority }
                let next = try await vault.refresh(for: ticket, rejected: rejected) { [weak self] old in
                    guard let self else { throw PlaybackTransportError.staleAuthority }
                    return try await self.rotate(old, expected: expected)
                }
                try require(expected)
                candidate = next
                result = .refreshed
            case .clearSession(let id, let server, let scope):
                op = id
                endPlaybackSession()
                revoke(retireConnection: false, keepingItem: false)
                let old = ticket
                ticket = nil; candidate = nil
                if let old { try await vault.revoke(old) }
                try require(expected)
                if scope == .connection {
                    // Reset connection: forget the server, its session and its caches.
                    selected = nil
                    requestedInput = nil
                    try await cache.purge(server: server)
                    try require(expected)
                    onHostRequest?(.clearCaches(server: server, account: nil))
                } else {
                    selected?.account = nil
                    selected?.enrollment = nil
                }
                try store.replace(JSONEncoder().encode(selected), for: identity.selectionKey)
                result = .done
            case .persist(let slot, let bytes):
                guard let selection = selected else { throw PlaybackTransportError.staleAuthority }
                try ControllerStateStore(store: store, namespace: selection.server).write(slot: slot, bytes: Data(bytes))
                return
            default: return
            }
            try require(expected)
            if let op { driver?.send(.effect(op: op, result: result)) }
            if case .refresh = effect {
                restoreAfterRotation()
                // An item the rotation withdrew while it played loads again.
                if parked?.resumes == true { resumeParked() }
            }
        } catch {
            guard expected == operation, !Task.isCancelled else { return }
            if let op {
                // No answer is `.network`, which the lifecycle backs off and
                // retries by itself; `.invalid` would be an outage it waits out
                // for the user (and, on verification, a refusal).
                let failure: ConnectionFailure
                switch error {
                case DirectConnectionHost.Failure.http(let status): failure = .http(status: UInt16(clamping: status))
                case DirectConnectionHost.Failure.unavailable, DirectConnectionHost.Failure.stale: failure = .network
                default: failure = .invalid
                }
                driver?.send(.effect(op: op, result: .failed(failure: failure)))
            } else {
                // A failed durable controller write must not leave access visible.
                revoke(retireConnection: false)
                throw error
            }
        }
    }
    private func rotate(_ old: SessionVault.Credentials, expected: UUID) async throws -> SessionVault.Credentials {
        try require(expected)
        let current = try NativeSessionCredential(old.bytes)
        let bytes = try await request("api/v1/auth/refresh", method: "POST", body: RefreshWire(refresh_token: current.refresh))
        try require(expected)
        // Same account and same device session, or the rotation is refused.
        return .init(bytes: try NativeSessionCredential(refreshed: bytes, replacing: current).encoded())
    }
    private func request(_ path: String, query: [URLQueryItem] = [], method: String = "GET", headers: [String: String] = [:], body: (any Encodable)? = nil) async throws -> Data {
        var headers = headers
        if headers["Accept"] == nil { headers["Accept"] = "application/json" }
        if headers["User-Agent"] == nil { headers["User-Agent"] = NativeDeviceLogin.userAgent }
        if body != nil { headers["Content-Type"] = "application/json" }
        let (bytes, code) = try await connection.request(path: path, query: query, method: method, headers: headers,
            body: try body.map { try JSONEncoder().encode($0) })
        guard (200..<300).contains(code) else { throw DirectConnectionHost.Failure.http(code) }
        guard bytes.count <= 32 * 1024 * 1024 else { throw PlaybackTransportError.staleAuthority }
        return bytes
    }
    private func authorized(_ path: String, query: [URLQueryItem] = [], reportFailures: Bool = true, method: String = "GET", headers: [String: String] = [:], body: (any Encodable)? = nil) async throws -> Data {
        guard let candidate else { throw PlaybackTransportError.staleAuthority }
        let credential = try NativeSessionCredential(candidate.bytes)
        var headers = headers
        headers["Authorization"] = "Bearer \(credential.access)"
        let expected = operation
        let shared = authority
        do {
            let bytes = try await request(path, query: query, method: method, headers: headers, body: body)
            try require(expected)
            guard self.candidate == candidate else { throw PlaybackTransportError.staleAuthority }
            return bytes
        } catch {
            if reportFailures, expected == operation, self.candidate == candidate, let shared {
                switch error {
                case DirectConnectionHost.Failure.http(401):
                    revoke(retireConnection: false)
                    driver?.send(.unauthorized(epoch: shared.epoch))
                case DirectConnectionHost.Failure.http(403):
                    revoke(retireConnection: false)
                    driver?.send(.accessStale(epoch: shared.epoch))
                case DirectConnectionHost.Failure.http(let code) where code < 500:
                    break // The server answered; nothing about the session changed.
                default:
                    // No answer or a server error: the lifecycle checks the
                    // server. Native permits stay bound to the verified lease.
                    driver?.send(.unreachable(epoch: shared.epoch))
                }
            }
            throw error
        }
    }

    /// Bounded movie browse for the engineering flow, using authenticated shared
    /// API identities and reference hydration. Full parity navigation is deferred.
    public func browse() async throws {
        guard let lifetime, let access else { throw PlaybackTransportError.staleAuthority }
        try lifetime.requireCurrent()
        let attempt = UUID()
        browseAttempt = attempt
        items = []
        let bytes = try await authorized("api/v1/media/query", method: "POST", body: MediaQueryWire(
            filters: .init(media_type: "movie", genres: [], library_ids: access.permittedLibraryIds),
            sort: .init(primary: "title", order: "ascending"), pagination: .init(offset: 0, limit: 20)))
        try lifetime.requireCurrent()
        guard browseAttempt == attempt else { throw NativeRequestError.stale }
        try Task.checkCancellation()
        guard let rows = try? JSONDecoder().decode(NativeEnvelope<[MediaQueryWire.Row]>.self, from: bytes).data, rows.count <= 20 else {
            throw NativeRequestError.undecodable
        }
        let targets = try rows.map { row -> ContentId in
            guard let id = row.id, id.count == 1, let movie = id["Movie"] else {
                throw NativeRequestError.undecodable
            }
            return ContentId(kind: .movie, mediaId: movie)
        }
        if targets.isEmpty { items = []; notify("No available movies"); return }
        let grant = FeatureGrant(accountId: access.accountId, serverId: access.serverId,
                                 policyRevision: access.policyRevision, corpusRevision: access.corpusRevision,
                                 permittedLibraries: access.permittedLibraryIds)
        let request = try ReferenceRequestHandle(grant: grant, requestId: UUID().uuidString.lowercased(),
                                                 items: targets)
        let response = try await send(request.request().native(content: true)).requireSuccess()
        try lifetime.requireCurrent()
        guard browseAttempt == attempt else { throw NativeRequestError.stale }
        let movies = await Task.detached(priority: .userInitiated) {
            try? request.decodeMovies(status: UInt16(clamping: response.status),
                                      retryAfter: response.header("retry-after"), body: response.body)
        }.value
        try lifetime.requireCurrent()
        try Task.checkCancellation()
        guard browseAttempt == attempt else { throw NativeRequestError.stale }
        guard let movies else {
            revoke(retireConnection: false)
            throw PlaybackTransportError.staleAuthority
        }
        items = try movies.map { movie in
            guard let uuid = UUID(uuidString: movie.fileId),
                  let logical = UUID(uuidString: movie.route.item.mediaId) else {
                throw NativeRequestError.undecodable
            }
            let fileExtension = movie.fileName.map { ($0 as NSString).pathExtension }
            return Item(id: uuid, title: movie.title, movie: logical, browseID: attempt, facts: EngineFacts(
                fileExtension: fileExtension, videoCodec: nil, audioCodec: nil, colorTransfer: nil,
                localEngine: true, primaryRefused: false))
        }
        notify(items.isEmpty ? "No available movies" : "Choose a movie")
    }

    /// The engineering browse's item, from its device-local checkpoint.
    public func play(_ item: Item, resume: Bool = true) async throws {
        guard let shared = authority, item.browseID == browseAttempt,
              items.contains(where: { $0.id == item.id && $0.movie == item.movie })
                || (parked?.request.file == item.id && parked?.request.logical == item.movie
                    && parked?.request.authority.epoch == shared.epoch)
        else { throw PlaybackTransportError.staleAuthority }
        let request = NativePlaybackRequest(authority: shared, file: item.id, logical: item.movie, kind: .movie,
                                            title: item.title, startMS: 0, facts: item.facts,
                                            intent: resume ? .resume : .replayFromBeginning)
        let cache = self.cache
        try await load(request, replacement: .userRequested) { permit in
            var fact: ProgressFact = .absent
            if let bytes = try await cache.read(item.id.uuidString, permit: permit) {
                let saved = try JSONDecoder().decode(Checkpoint.self, from: bytes)
                fact = .recorded(row: ProgressRow(positionMs: saved.positionMS, durationMs: saved.durationMS,
                                                   completed: false, pendingMutation: false))
            }
            return startPositionMs(start: resume ? .saved : .fromBeginning, fact: fact, policy: serverResumePolicy()) ?? 0
        }
    }

    /// Plays `request`: its media file from `request.startMS`, under the
    /// session it was made in, replacing anything loaded or parked.
    ///
    /// - Returns once the item is loaded at its start. A refused activation
    ///   leaves it paused for Play to retry. `playback` then reports
    ///   buffering, playing, paused, the end of the file or why it stopped.
    /// - Throws `PlaybackTransportError.staleAuthority` for a request from
    ///   another account, server or session, before any request is sent, and
    ///   when another play, a close or the session's end supersedes it;
    ///   `.proxyIsolationUnavailable` on the direct route while a system proxy
    ///   is on; `.notAllowed` when this account may not play films;
    ///   `.ticketRefused(status:)` when the server refuses the file's
    ///   ticket, and `.streamRefused(status:)` its stream;
    ///   `.ticketUnavailable` when the server cannot be reached for
    ///   the ticket or, on the local engine, for the file's bytes; and
    ///   `.streamFailed` when the engine refuses the file before the start,
    ///   which `playback` reports as `.stopped(.unplayable(engine:))`; and
    ///   `.unsupported` when the server says that nothing here shows the file.
    ///   None of these ends the session.
    public func play(_ request: NativePlaybackRequest, tap: PlaybackDiagnostics.Span? = nil) async throws {
        try await load(request, replacement: .userRequested, tap: tap)
    }

    /// Admission and loading for every request. `resolveStart`, when given,
    /// decides the start once the previous item's checkpoints are written.
    /// The server picks the engine and the form of the film. Without its answer
    /// Rust picks from the request's facts (`choosePlaybackEngine`). `refused`
    /// is the engine that just gave up on the film. `answered`: the server has
    /// said already what comes next.
    private func load(_ request: NativePlaybackRequest, refused: NativePlaybackEngine? = nil, continuing: Bool = false,
                      sameFilm: Bool = false, answered: Bool = false,
                      replacement: NativeMediaSession.Replacement = .automatic, tap: PlaybackDiagnostics.Span? = nil,
                      resolveStart: (@MainActor (ScopedContentCache.Permit) async throws -> UInt64)? = nil) async throws {
        playback.offer = nil
        guard let lease = lifetime, let permit = cachePermit, let deadline = verifiedDeadline, let shared = authority,
              request.authority.server == shared.server, request.authority.account == shared.account,
              request.authority.epoch == shared.epoch
        else { throw PlaybackTransportError.staleAuthority }
        try lease.requireCurrent()
        if connection.profile?.direct == true, !PlaybackCookieLease.systemProxyIsDisabled() {
            // Refused before anything loads; the session is untouched.
            throw PlaybackTransportError.proxyIsolationUnavailable
        }
        stopBroadcast()
        endExcerpt()
        releaseCatalogMedia()
        if !continuing {
            reportProgress(.stop)
            playedFilm = nil
        }
        let film: NativeFilm
        if continuing || sameFilm, let same = self.film, same.file == request.file { film = same }
        else {
            endFilm()
            film = try NativeFilm(file: request.file, after: lastFilm)
            // Others may have watched the film before.
            _ = film.watchTogether(request.together)
            if let source = request.source { try film.pick(source) }
            film.allow(allowedNow)
            self.film = film
            lastFilm = film
            watchConnection(of: film)
            if request.file != languagesFile, !request.nextEpisode {
                languages = FilmLanguages(audioLanguage: nil, subtitleLanguage: nil, subtitleMode: nil)
            }
            languagesFile = request.file
        }
        film.replaced = false
        let attempt = UUID()
        mediaAttempt = attempt
        timeline.start(tap)
        transport.invalidate()
        local.invalidate()
        media.clearPresentation(for: replacement)
        currentMedia = nil
        currentRequest = nil
        activeEngine = nil
        pendingStartUS = nil
        localLatest = nil
        // The place in the film stays in view while it is loaded again.
        if !continuing { observation = nil }
        playbackStop = nil
        ended = false
        playIntent = false
        admissionFailure = nil
        requested = request
        loading = attempt
        loadingEngine = nil
        notify()
        defer {
            if loading == attempt {
                timeline.stop(Task.isCancelled ? .cancelled : .failed)
                loading = nil
                loadingEngine = nil
                notify()
            }
        }
        let checkpoint = PlaybackDiagnostics.shared.begin(.checkpointWait)
        await checkpointsWritten()
        checkpoint?.finish(lease.isCurrent && mediaAttempt == attempt ? .completed : .cancelled)
        try lease.requireCurrent()
        guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
        var request = request
        if let resolveStart {
            request.startMS = try await resolveStart(permit)
            try lease.requireCurrent()
            guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
        }
        loadingStartMS = request.startMS
        if !answered {
            let answer = try await ask(film, at: request.startMS)
            try lease.requireCurrent()
            guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
            if film.notAllowed { throw PlaybackTransportError.notAllowed }
            switch (answer, refused) {
            case (.play, _): break
            case (.unplayable(let message, _), _): throw unplayable(attempt, engine: .local, saying: message)
            case (.noAnswer(away: false), .primary?): film.useOriginal()
            case (.noAnswer(away: false), .local?): throw unplayable(attempt, engine: .local)
            case (.noAnswer(away: false), nil) where film.start.stream == nil: break // the original once more
            case (.noAnswer, _):
                return try await reopen(request, .network, .primary, attempt: attempt, continuing: continuing, tap: timeline.origin)
            }
        }
        if let beginning = film.takeBeginning() {
            // The place that was asked for, and the one in view, are in another cut.
            request.startMS = beginning
            loadingStartMS = beginning
            observation = nil
        }
        film.files = [:]
        let engine: NativePlaybackEngine
        if let named = NativePlaybackEngine(playerName: film.start.player) { engine = named }
        else {
            let facts = request.facts
            let decision = choosePlaybackEngine(facts: EngineFacts(
                fileExtension: facts.fileExtension, videoCodec: facts.videoCodec, audioCodec: facts.audioCodec,
                colorTransfer: facts.colorTransfer, localEngine: true, primaryRefused: refused == .primary))
            switch decision.engine {
            case .primary: engine = .primary
            case .local: engine = .local
            case .unplayable: throw unplayable(attempt, engine: refused ?? .local)
            }
        }
        loadingEngine = engine
        timeline.chose(engine)
        notify()
        let endpoint = try connection.mediaEndpoint(mediaID: request.file, lifetime: lease)
        let file = request.file.uuidString.lowercased()
        let ticketSource: @MainActor () async throws -> PlaybackCookieTicket = { [weak self] in
            guard let self else { throw PlaybackTransportError.staleAuthority }
            try lease.requireCurrent()
            let phase: PlaybackDiagnostic.Phase = self.loading == attempt ? .ticket : .renewal
            let probe = PlaybackDiagnostics.shared.begin(phase, engine: engine, classifyUse: true)
            do {
                let ticket = try await self.ticket(file: file, lease: lease)
                guard lease.isCurrent, self.mediaAttempt == attempt else {
                    throw PlaybackTransportError.staleAuthority
                }
                self.accountLanguages = ticket.defaults
                self.episodeSequence = ticket.episodeSequence?.episodes
                // They are times in the title's own file. Another one comes with another ticket.
                self.episodeMarkers = self.otherFile == nil ? ticket.episodeSequence?.markers ?? [] : []
                self.episodeStops = ticket.episodeSequence?.stopAfter ?? []
                self.seriesDialogue = ticket.episodeSequence?.dialogue
                probe?.finish(lease.isCurrent && self.mediaAttempt == attempt ? .completed : .cancelled)
                return ticket
            } catch {
                let cancelled = error is CancellationError || !lease.isCurrent || self.mediaAttempt != attempt
                probe?.finish(cancelled ? .cancelled : .failed)
                throw error
            }
        }
        let again = { [self] (trouble: FilmTrouble) in
            guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
            let tap = timeline.origin
            timeline.stop(.failed)
            try await reopen(request, trouble, engine, attempt: attempt, continuing: continuing, tap: tap)
        }
        // The connection was too slow for this one, and the server has another by now.
        let isReplaced = { [self] in film.replaced && mediaAttempt == attempt }
        let loadOther = { [self] in
            if let refusal = film.refusal { throw unplayable(attempt, engine: engine, saying: refusal) }
            let tap = timeline.origin
            timeline.stop(.cancelled)
            try await load(request, continuing: continuing, sameFilm: true, answered: true, tap: tap)
        }
        if engine == .local {
            do { try await local.replace(endpoint: endpoint, ticketSource: ticketSource) }
            catch _ where isReplaced() { return try await loadOther() }
            catch PlaybackTransportError.streamFailed { return try await again(.unknown) }
            catch let error where continuing {
                guard let trouble = FilmTrouble(ticket: error) else { throw error }
                return try await again(trouble)
            }
            try lease.requireCurrent()
            guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
            if isReplaced() { return try await loadOther() }
            if admissionFailure == .streamFailed { return try await again(.unknown) }
            timeline.milestone(.playerReady)
            chooseLocalTracks(film)
            startSeekRepeated = false
            if request.startMS > 0 {
                // Prerolled paused at zero: seek to the start before playing. (VLC's
                // start-time option would make its clock and length relative to it.)
                let start = Double(request.startMS) / 1000
                timeline.seekingLocal(to: start, initial: true)
                do { try local.engine.seek(seconds: start) }
                catch {
                    timeline.finishLocalSeek(.failed)
                    return try await again(.unknown)
                }
                pendingStartUS = request.startMS * 1000
            } else {
                pendingStartUS = nil
            }
        } else {
            do { try await transport.replace(endpoint: endpoint, stream: film.start.stream, ticketSource: ticketSource) }
            catch _ where isReplaced() { return try await loadOther() }
            catch let error where continuing {
                guard let trouble = FilmTrouble(ticket: error) else { throw error }
                return try await again(trouble)
            }
            try lease.requireCurrent()
            guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
            if isReplaced() { return try await loadOther() }
            if request.startMS > 0 {
                let item = player.currentItem
                let seek = PlaybackDiagnostics.shared.begin(.startSeek, engine: .primary)
                let sought = await transport.begin(at: CMTime(seconds: Double(request.startMS) / 1000, preferredTimescale: 1000),
                                                   patience: primaryPatience)
                seek?.finish(mediaAttempt == attempt && lease.isCurrent ? (sought == true ? .completed : .failed) : .cancelled)
                try lease.requireCurrent()
                guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
                if isReplaced() { return try await loadOther() }
                // The seek can finish before the transport reports the failed
                // item: the item's own status says so at once.
                if item?.status == .failed { admissionFailure = .streamFailed }
                if admissionFailure != .streamFailed, sought == nil { return try await again(.network) }
                if admissionFailure != .streamFailed, sought == false {
                    // Nothing stays installed: no item, cookie or renewal.
                    transport.invalidate()
                    throw PlaybackTransportError.renewalFailed
                }
            }
            await choosePrimaryTracks(film, attempt: attempt)
            try lease.requireCurrent()
            guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
            if isReplaced() { return try await loadOther() }
            if player.currentItem?.status == .failed { admissionFailure = .streamFailed }
            if admissionFailure == .streamFailed {
                let trouble = await primaryTrouble()
                return try await again(trouble)
            }
        }
        currentMedia = request.file
        currentRequest = request
        if !continuing || channelPosition?.id != request.channelLaunchID { channelPosition = nil }
        progress.start(NativeWatchMedia(logical: request.logical, kind: request.kind),
                       binding: request.channelLaunchID == nil ? writes.viewingBinding : nil,
                       replay: request.intent == .replayFromBeginning, continuing: continuing,
                       channelOccurrence: request.channelOccurrence)
        currentTitle = request.title
        lastProgressUS = HostClock.sample().continuousUS
        activeEngine = engine
        parked = nil
        loading = nil
        loadingEngine = nil
        media.authorize(title: request.title, validUntilContinuousUS: deadline,
                        observationSource: engine == .local ? .localDecoder : .avPlayer)
        guard mediaAttempt == attempt, currentMedia != nil, lease.isCurrent else {
            throw PlaybackTransportError.staleAuthority
        }
        if engine == .primary { primaryReady() }
        timeline.milestone(.admission)
        if request.startPaused && !continuing {
            media.cancelAutomaticResume()
            notePlayback()
            notify()
            return
        }
        guard media.activateForPlayback(startingItem: true) else {
            // A pending pause or audio refusal keeps the authorized item
            // at its start. Neither runs the clock nor triggers a fallback.
            notePlayback()
            notify()
            return
        }
        do { try playActiveEngine() }
        catch {
            mediaStopped(.grantLapsed)
            throw PlaybackTransportError.staleAuthority
        }
        notePlayback()
        notify()
    }

    private func playActiveEngine() throws {
        playIntent = true
        if activeEngine == .local { try local.engine.play() }
        else { player.play() }
        issuedPlay = true
    }

    /// Nothing that is left plays the file from here on. `lost`: not because
    /// of the file. `refusal`: what the server says instead of the stream.
    private func unplayable(_ attempt: UUID, engine: NativePlaybackEngine, saying message: String? = nil,
                            lost: Bool = false, refusal: Int? = nil) -> PlaybackTransportError {
        // A superseded attempt (a newer play, a close) touches nothing the
        // newer one owns: its decoder failed because it was replaced.
        guard mediaAttempt == attempt else { return .staleAuthority }
        timeline.stop(.failed)
        reportProgress(.stop)
        mediaAttempt = UUID()
        transport.invalidate()
        local.invalidate()
        media.clearPresentation()
        if loading == attempt {
            loading = nil
            loadingEngine = nil
        }
        // What the viewer has seen some of can be played.
        let played = film?.played == true, lost = lost || played
        let tooSlow = film?.tooSlow == true, busy = film?.busy == true
        if let message {
            playbackStop = .refused(message, again: played || busy)
            playback.offer = film?.offer
        } else { playbackStop = lost ? .streamFailed : .unplayable(engine: engine) }
        endFilm()
        notify("This file cannot be played on this device")
        if let message { return busy ? .busy(message) : .unsupported(message) }
        guard lost else { return .streamFailed }
        return tooSlow ? .tooSlow : refusal.map { .streamRefused(status: $0) } ?? .ticketUnavailable
    }

    // MARK: Soundtrack and subtitles

    /// By the rule every Ferrex app shares, before anything is heard.
    private func chooseLocalTracks(_ film: NativeFilm) {
        guard let account = accountLanguages else { return }
        let engine = local.engine
        let wishes = film.preferences(account, wantedLanguages, audio: engine.audioTracks, own: engine.subtitleTracks,
                                      dialogue: seriesDialogue)
        // Without a decision VLC keeps its own.
        guard let chosen = (try? engine.applyTrackPolicy(wishes))?.subtitleId,
              case .file? = film.known(chosen, among: [])?.source else { return }
        // The film does not wait for a file, nor does the viewer.
        let turn = film.turn
        Task { @MainActor [weak self] in try? await self?.showFile(chosen, of: film, turn: turn) }
    }

    private func choosePrimaryTracks(_ film: NativeFilm, attempt: UUID) async {
        let limit = ContinuousClock.now.advanced(by: .seconds(15))
        while player.currentItem?.status == .unknown, admissionFailure == nil, mediaAttempt == attempt,
              ContinuousClock.now < limit, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(20))
        }
        guard let item = player.currentItem, item.status == .readyToPlay, let lease = lifetime else { return }
        try? await audioTracks.prepareAudio(item: item, authorization: { lease.isCurrent }, inspectPlain: false)
        await choosePrimaryTracks(film, of: item)
    }

    /// `audioTracks` knows the item's soundtracks already.
    private func choosePrimaryTracks(_ film: NativeFilm, of item: AVPlayerItem) async {
        guard let account = accountLanguages else { return }
        try? await audioTracks.prepareSubtitles(for: item)
        guard self.film === film, player.currentItem === item else { return }
        // Without a decision AVPlayer keeps its own.
        _ = try? audioTracks.applyTrackPolicy(film.preferences(account, wantedLanguages, audio: audioTracks.audioTracks,
                                                               own: audioTracks.subtitleTracks, dialogue: seriesDialogue))
        chosenItem = item
    }

    /// A subtitle file from beside the film, unless something else is chosen
    /// before it is here.
    private func showFile(_ id: String, of film: NativeFilm, turn: Int) async throws {
        let attempt = mediaAttempt
        try await film.show(id, in: local.engine, through: local.lease) { [self] in
            mediaAttempt == attempt && self.film === film && film.turn == turn
        }
    }

    /// The film from here on as the viewer wants it by now. What plays goes on
    /// until the server has said how, and for good when it is that already or
    /// the server refuses. Returns whether something else plays.
    private func change(_ film: NativeFilm) async throws -> Bool {
        guard let request = currentRequest else { throw LocalMediaError.revoked }
        let attempt = mediaAttempt
        let asked = placeUS.map { $0 / 1000 } ?? request.startMS
        let answer = try await ask(film, at: asked)
        guard mediaAttempt == attempt, self.film === film else { throw LocalMediaError.revoked }
        switch answer {
        case .play(_, let same):
            if !same { try await loadAnswer(askedAt: asked) }
            return !same
        case .unplayable(let message, ends: true):
            mediaStopped(.refused(message, again: true))
            throw LocalMediaError.revoked
        case .unplayable(let message, _): throw LocalMediaError.refused(message)
        case .noAnswer: throw LocalMediaError.unavailableTrack
        }
    }

    /// The film goes on in the form that the server has just named.
    private func loadAnswer(askedAt asked: UInt64) async throws {
        guard var request = currentRequest else { return }
        // Not from where it was asked: it played on, or the viewer moved it.
        request.startMS = placeUS.map { $0 / 1000 } ?? asked
        let rate = playback.rate
        do { try await load(request, continuing: true, answered: true) }
        catch {
            notLoadedAgain(request)
            throw error
        }
        setPlaybackRate(rate)
    }

    /// Where the viewer is in the film, or on the way to.
    private var placeUS: UInt64? { jump?.to ?? pendingStartUS ?? observation?.positionUS }
    /// Where the item is, or where a jump takes it.
    public var placeMS: UInt64? { placeUS.map { $0 / 1_000 } }

    // MARK: What the connection carries

    /// The most bits a second that this film may take where it is loaded now.
    private var allowedNow: UInt64? { network.isExpensive ? mobileDataLimit() : nil }

    /// Looks once a second at how the film loads, for as long as it is open.
    private func watchConnection(of film: NativeFilm) {
        Task { @MainActor [weak self] in
            while (try? await Task.sleep(for: .seconds(1))) != nil {
                guard let self, self.film === film else { return }
                // Mobile data can begin and end in the middle of a film, and so can the viewer's limit for it.
                film.allow(self.allowedNow)
                if let loading = self.filmLoading { self.follow(film.loads(loading), of: film) }
                self.publishPlayback() // It can be too slow for anything.
            }
        }
    }

    /// How the film loads, while it should play.
    private var filmLoading: FilmLoading? {
        guard let engine = activeEngine ?? loadingEngine, loading != nil || playIntent else { return nil }
        let position = loading != nil ? loadingStartMS : (placeUS ?? 0) / 1000
        // A film that is loaded again gets its speed back only once it is there.
        let pace = loading != nil ? nil : UInt32((playback.rate * 100).rounded())
        switch engine {
        case .local:
            return FilmLoading(waiting: loading != nil || observation?.playing != true, positionMs: position,
                               loadedMs: nil, received: local.received, pace: pace)
        case .primary:
            let loaded = player.currentItem?.loaded
            let place = Double(position) / 1000
            let end = loaded?.ranges.first {
                $0.end.isNumeric && $0.start.seconds - 0.5 <= place && place <= $0.end.seconds + 0.5
            }?.end.seconds
            return FilmLoading(waiting: loading != nil || player.timeControlStatus != .playing, positionMs: position,
                               loadedMs: UInt64(max(place, end ?? 0) * 1000), received: loaded?.bytes.map { UInt64($0) },
                               pace: pace)
        }
    }

    private func follow(_ advice: FilmAdvice, of film: NativeFilm) {
        switch advice {
        case .goOn: break
        case .ask: Task { @MainActor [weak self] in await self?.adapt(film) }
        case .measure(let bytes, let withinMS):
            let lease = transport.lease ?? local.lease
            Task { @MainActor [weak self] in
                let found = await lease?.measure(bytes, within: .milliseconds(withinMS))
                if film.measured(bytes: found?.bytes ?? 0, ms: found?.ms ?? 0) { await self?.adapt(film) }
            }
        }
    }

    /// The film from here on as this connection carries it, or as it may on
    /// this one. It goes on as it is until the server has said how, and for
    /// good if the server does not, unless it takes more than the viewer
    /// allows.
    private func adapt(_ film: NativeFilm) async {
        let asked = loading != nil ? loadingStartMS : (placeUS ?? 0) / 1000
        guard self.film === film, let answer = try? await ask(film, at: asked) else { return }
        switch answer {
        case .play(_, same: false): break
        case .unplayable(let message, ends: true):
            guard loading != nil else { return mediaStopped(.refused(message, again: true)) }
            film.refusal = message
        default: return film.kept()
        }
        if loading != nil {
            // `load` goes on with it as soon as it stops waiting for this one.
            film.replaced = true
            transport.invalidate()
            local.invalidate()
        } else { try? await loadAnswer(askedAt: asked) }
    }

    /// AVPlayer never reports sound without a picture. Only a server that
    /// answered can know a better way.
    private func missesPicture() -> Bool {
        guard foreground, film?.start.player != nil, player.currentItem?.presentationSize == .zero else {
            soundOnlySince = nil
            return false
        }
        let since = soundOnlySince ?? .now
        soundOnlySince = since
        return since.duration(to: .now) > .seconds(3)
    }

    /// One media file's cookie ticket, through the session's bearer. A refusal
    /// keeps its status; no answer or a server error asks again later.
    private func ticket(file: String, lease: NativeResourceLifetime) async throws -> PlaybackCookieTicket {
        let bytes: Data
        do {
            bytes = try await authorized("api/v1/stream/\(file)/ticket",
                                         query: [URLQueryItem(name: "transport", value: "cookie_v1")])
        } catch DirectConnectionHost.Failure.unavailable {
            throw PlaybackTicketUnavailable() // a scheduled renewal asks again
        } catch DirectConnectionHost.Failure.http(let code) where code >= 500 {
            throw PlaybackTicketUnavailable(status: code)
        } catch DirectConnectionHost.Failure.http(let code) {
            throw PlaybackTransportError.ticketRefused(status: code)
        }
        try lease.requireCurrent()
        do { return try JSONDecoder().decode(NativeEnvelope<PlaybackCookieTicket>.self, from: bytes).data }
        catch { throw PlaybackTransportError.invalidTicket }
    }

    // MARK: Looking back

    /// The picture on the screen now and its place in the film. Nil while there is none to trust: before the first
    /// one, on the way to another place, behind other apps, and on a channel, which goes on without anybody.
    public func displayedFrame() -> PlaybackFrame? {
        guard watchesPictures, foreground, lifetime?.isCurrent == true, currentMedia != nil, loading == nil, issuedPlay,
              jump == nil, pendingStartUS == nil, currentRequest?.channelLaunchID == nil else { return nil }
        if activeEngine == .local {
            guard let latest = localLatest, let pixels = local.engine.displayedPixels else { return nil }
            return PlaybackFrame(positionMS: latest.positionUS / 1_000, pixels: pixels, film: local.engine.videoSize)
        }
        guard let screen, screen.trusted, screen.item === player.currentItem, !transport.replacingItem else { return nil }
        let now = player.currentTime()
        guard now.isNumeric, now.seconds >= 0, now.seconds < 604_800,
              let pixels = screen.output.copyPixelBuffer(forItemTime: now, itemTimeForDisplay: nil) else { return nil }
        return PlaybackFrame(positionMS: UInt64(now.seconds * 1_000), pixels: pixels)
    }

    private func watchScreen() {
        let watched = watchesPictures && foreground && (activeEngine ?? loadingEngine) == .primary
        guard let item = watched ? player.currentItem : nil else { return leaveScreen() }
        guard screen?.item !== item else { return }
        leaveScreen()
        screen = PrimaryScreen(item)
    }

    private func leaveScreen() {
        screen?.leave()
        screen = nil
    }

    /// Shows a few seconds of what has played, beside a paused item or after the last one. What waits or plays here
    /// stays as it is. Refused for another session, while something plays or opens, and in a watch party.
    public func openExcerpt(of played: NativePlayedFilm, fromMS start: UInt64, lengthMS: UInt64) throws -> NativeExcerpt {
        // Both players count on from here in signed numbers.
        let (end, overflow) = start.addingReportingOverflow(lengthMS)
        guard (1...NativeExcerpt.longestMS).contains(lengthMS), !overflow, end < UInt64(Int64.max) / 1_000 else {
            throw LocalMediaError.invalidRange
        }
        guard foreground, let lease = lifetime, lease.isCurrent, let shared = authority,
              played.request.authority.server == shared.server, played.request.authority.account == shared.account,
              played.request.authority.epoch == shared.epoch, !playIntent, loading == nil, storyHold == nil,
              catalogMedia == nil, media.routeUserCommand == nil else { throw PlaybackTransportError.staleAuthority }
        if connection.profile?.direct == true, !PlaybackCookieLease.systemProxyIsDisabled() {
            throw PlaybackTransportError.proxyIsolationUnavailable
        }
        stopBroadcast()
        endExcerpt()
        played.film.allow(allowedNow)
        let file = played.file
        let next = NativeExcerpt(of: played, fromMS: start, lengthMS: lengthMS, access: .init(
            lifetime: lease,
            send: { [weak self] request in
                guard let self else { throw PlaybackTransportError.staleAuthority }
                return try await self.send(request)
            },
            endpoint: { [connection] in try connection.mediaEndpoint(mediaID: file, lifetime: lease) },
            ticket: { [weak self] in
                guard let self else { throw PlaybackTransportError.staleAuthority }
                return try await self.ticket(file: file.uuidString.lowercased(), lease: lease)
            },
            sound: { [weak self] engine in self?.media.activateForExcerpt(engine: engine) == true },
            close: { [weak self] film in self?.close(film) },
            ended: { [weak self] ended in
                guard let self, self.excerpt === ended else { return }
                self.excerpt = nil
                self.media.excerptEnded()
            }))
        excerpt = next
        next.begin()
        return next
    }

    private func endExcerpt() { excerpt?.stop() }

    /// The ticket only authorizes one HLS feed. This player has neither
    /// login cookies nor an ordinary playback journal or companion target.
    public func openBroadcast(screen: UUID, key: UUID) throws -> AVPlayer {
        guard foreground, nativelyVerified, canBrowse, currentMedia == nil,
              loading == nil, catalogMedia == nil, !playIntent, requested == nil,
              storyHold == nil, media.routeUserCommand == nil,
              let host = connection as? DirectConnectionHost else { throw NativeRequestError.stale }
        if connection.profile?.direct == true, !PlaybackCookieLease.systemProxyIsDisabled() {
            throw PlaybackTransportError.proxyIsolationUnavailable
        }
        let url = try host.broadcastManifest(screen: screen, key: key)
        endExcerpt()
        stopBroadcast()
        let tuned = BroadcastPlayback.player(at: url)
        broadcastPlayer = tuned
        return tuned
    }

    public func stopBroadcast(_ expected: AVPlayer? = nil) {
        guard let current = broadcastPlayer, expected == nil || expected === current else { return }
        broadcastPlayer = nil
        current.pause()
        current.replaceCurrentItem(with: nil)
    }

    // MARK: Waiting for AVPlayer

    private func observePrimaryWait() {
        let state = player.timeControlStatus
        let waits = playIntent && state == .waitingToPlayAtSpecifiedRate
        timeline.waiting(waits, playing: state == .playing && player.rate > 0)
        if let item = player.currentItem, loading == nil {
            // While it does not wait, AVPlayer loads as much as it likes.
            let enough = waits ? max(item.preferredForwardBufferDuration, CookiePlaybackTransport.enough) : 0
            if item.preferredForwardBufferDuration != enough { item.preferredForwardBufferDuration = enough }
        }
        if !waits, pictureEnd == nil {
            primaryWait?.cancel()
            primaryWait = nil
        } else if primaryWait == nil {
            primaryWait = Task { @MainActor [weak self] in await self?.outwaitPrimary() }
        }
    }

    /// Where the picture stood still, if AVPlayer goes on without one. It says
    /// that it plays, to the end, when the server refuses what comes next.
    private var pictureEnd: Double? {
        guard film?.start.stream != nil, player.timeControlStatus == .playing, let item = player.currentItem,
              item.status == .readyToPlay else { return nil }
        let now = player.currentTime().seconds
        let loaded = item.loadedTimeRanges.map(\.timeRangeValue)
        // The last seconds are not worth it, and lengths are not that exact.
        guard now + 5 < item.duration.seconds,
              !loaded.contains(where: { $0.start.seconds - 0.5 < now && now < $0.end.seconds + 0.5 }) else { return nil }
        return loaded.map(\.end.seconds).filter { $0 < now && now < $0 + 3 }.max() ?? now
    }

    /// AVPlayer can wait for ever: for a server that went away in the middle of
    /// an answer, for a stream that the server has ended, and with everything
    /// it needs once a server has failed or while one is hardly fast enough.
    private func outwaitPrimary() async {
        var loaded = player.currentItem?.loaded
        var quiet = 0, ready = 0
        var look: Task<Void, Never>?
        defer { look?.cancel() }
        while quiet < primaryPatience {
            if let end = pictureEnd {
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
                let trouble = await streamTrouble()
                guard !Task.isCancelled else { return }
                if pictureEnd != nil {
                    if let trouble { return stopWaiting(trouble, at: end) }
                    // Near its end AVPlayer no longer lists all that it has.
                    do { try await Task.sleep(for: .seconds(5)) } catch { return }
                    continue
                }
            }
            // Counted, because the time an app is suspended does not count.
            do { try await Task.sleep(for: .seconds(1)) } catch { return }
            guard !Task.isCancelled else { return }
            let now = player.currentItem?.loaded
            quiet = now == loaded ? quiet + 1 : 0
            loaded = now
            ready = player.currentItem?.isPlaybackLikelyToKeepUp == true ? ready + 1 : 0
            if ready >= 2 {
                player.playImmediately(atRate: player.defaultRate)
            } else if quiet % 5 == 2 {
                look?.cancel()
                look = Task { @MainActor [weak self] in
                    guard case .refused(let status, let mediaError)? = await self?.streamTrouble(),
                          status == 404 || mediaError != nil, !Task.isCancelled else { return }
                    self?.stopWaiting(.refused(status: status, mediaError: mediaError))
                }
            }
        }
        stopWaiting(.network)
    }

    private func stopWaiting(_ trouble: FilmTrouble, at seconds: Double? = nil) {
        primaryWait?.cancel()
        primaryWait = nil
        reportPlayerFailure(.primary)
        recover(.primary, trouble, at: seconds.map { UInt64(max(0, $0) * 1_000_000) })
    }

    private func cancelPrimaryObservations() {
        loadedRanges?.invalidate()
        loadedRanges = nil
        inspectingAudio?.cancel()
        inspectingAudio = nil
        inspectedItem = nil
        audioTracks.invalidate()
    }

    private func primaryItemInstalled() {
        // A new cookie grant can change the item without changing the
        // playback attempt. Retire its observations even while paused.
        cancelPrimaryObservations()
        watchScreen()
        if activeEngine == .primary { playback.sound?.resetTrackEvidence() }
        guard let item = player.currentItem, loadingEngine == .primary else { return }
        // A positive loaded duration indicates buffered media. It does not
        // expose when the URL loader received the first network byte.
        let attempt = mediaAttempt
        loadedRanges = item.observe(\.loadedTimeRanges, options: [.initial, .new]) { [weak self] observed, _ in
            let current = ObjectIdentifier(observed)
            Task { @MainActor [weak self] in
                guard let self, self.mediaAttempt == attempt, self.lifetime?.isCurrent == true,
                      let item = self.player.currentItem, ObjectIdentifier(item) == current,
                      item.loadedTimeRanges.contains(where: { value in
                          let seconds = value.timeRangeValue.duration.seconds
                          return seconds.isFinite && seconds > 0
                      }) else { return }
                self.loadedRanges?.invalidate()
                self.loadedRanges = nil
                self.timeline.milestone(.loadedRangeProxy)
            }
        }
    }

    /// Layer readiness is a display proxy. It does not change the owner's
    /// existing fallback threshold, which uses primary playing state.
    public func primaryDisplayReady(_ item: AVPlayerItem) {
        guard (activeEngine ?? loadingEngine) == .primary, player.currentItem === item,
              lifetime?.isCurrent == true else { return }
        timeline.milestone(.displayReadyProxy)
    }

    // Loading track capabilities never blocks play, a seek or ticket renewal.
    // A replacement item (including a new cookie grant) gets its own inspection.
    private func primaryReady() {
        guard activeEngine == .primary || loadingEngine == .primary, let item = player.currentItem,
              item.status == .readyToPlay, let lease = lifetime, lease.isCurrent else { return }
        timeline.milestone(.playerReady)
        guard activeEngine == .primary, inspectedItem !== item else { return }
        inspectingAudio?.cancel()
        audioTracks.invalidate()
        inspectedItem = item
        let attempt = mediaAttempt
        let tracks = audioTracks
        inspectingAudio = Task { @MainActor [weak self, weak item] in
            guard let item, !Task.isCancelled, self?.player.currentItem === item, lease.isCurrent else { return }
            let check = PlaybackDiagnostics.shared.begin(.audioInspection, engine: .primary)
            let failed: Bool
            do {
                try await tracks.prepareAudio(item: item, authorization: { lease.isCurrent })
                failed = false
            } catch { failed = true }
            guard let self, !Task.isCancelled, self.mediaAttempt == attempt,
                  self.player.currentItem === item, lease.isCurrent else { check?.finish(.cancelled); return }
            check?.finish(failed ? .failed : .completed)
            if !failed, let film = self.film {
                // The adapter forgot the subtitles too, which a jump back needs.
                if film.start.stream != nil { try? await tracks.prepareSubtitles(for: item) }
                // A new grant can bring a new item, which knows nothing of the last one's tracks.
                if self.chosenItem !== item { await self.choosePrimaryTracks(film, of: item) }
            }
            guard !Task.isCancelled, self.mediaAttempt == attempt, self.player.currentItem === item else { return }
            self.inspectingAudio = nil
            self.sampleSound(.sound, inspectionFailed: failed)
        }
    }

    private func reportPlayerFailure(_ engine: NativePlaybackEngine) {
        guard let sound = playback.sound else { return }
        // A terminal media error alone cannot be attributed to the audio decoder.
        PlaybackDiagnostics.shared.report(.playerFailure, engine: engine, sound: sound, outcome: .failed)
    }

    public var localVideoSize: CGSize {
        guard activeEngine == .local, lifetime?.isCurrent == true else { return .zero }
        return local.engine.videoSize
    }

    public func playbackTracks() async throws -> NativePlaybackTracks {
        guard currentMedia != nil, lifetime?.isCurrent == true, let activeEngine else { throw LocalMediaError.revoked }
        switch activeEngine {
        case .local:
            let engine = local.engine
            let own = engine.subtitleTracks
            return NativePlaybackTracks(generation: engine.generation, audio: engine.audioTracks,
                                        subtitles: film?.menu(own) ?? own, canDisableSubtitles: true)
        case .primary:
            guard let item = player.currentItem, item.status == .readyToPlay,
                  !transport.replacingItem else { throw LocalMediaError.unavailableTrack }
            let attempt = mediaAttempt
            primaryReady()
            await inspectingAudio?.value
            try Task.checkCancellation()
            try await audioTracks.prepareSubtitles(for: item)
            guard attempt == mediaAttempt, lifetime?.isCurrent == true, player.currentItem === item,
                  !transport.replacingItem else { throw LocalMediaError.revoked }
            let own = audioTracks.subtitleTracks
            return NativePlaybackTracks(generation: audioTracks.generation, audio: audioTracks.audioTracks,
                                        subtitles: film?.menu(own) ?? own,
                                        canDisableSubtitles: own.isEmpty || audioTracks.canDisableSubtitles)
        }
    }

    /// Returns once the player shows the choice. Subtitles that only another
    /// stream has take a moment: the film plays on, and goes on as it was when
    /// the server has none (`LocalMediaError.refused`, or `.unavailableTrack`
    /// when it does not say why).
    public func selectTrack(_ choice: NativePlaybackTracks.Selection, generation: UUID) async throws {
        guard currentMedia != nil, lifetime?.isCurrent == true, let activeEngine, let film else { throw LocalMediaError.revoked }
        switch activeEngine {
        case .local: guard local.engine.generation == generation else { throw LocalMediaError.revoked }
        case .primary:
            guard generation == audioTracks.generation, !transport.replacingItem,
                  let item = player.currentItem, inspectedItem === item else { throw LocalMediaError.revoked }
        }
        switch choice {
        case .audio(let id):
            let own = activeEngine == .local ? local.engine.audioTracks : audioTracks.audioTracks
            if activeEngine == .local { try local.engine.selectAudio(id: id) } else { try audioTracks.selectAudio(id: id) }
            film.hears(id, among: own)
            languages = FilmLanguages(audioLanguage: own.first { $0.id == id }?.language,
                                      subtitleLanguage: languages.subtitleLanguage, subtitleMode: languages.subtitleMode)
        case .subtitle(let id): try await selectSubtitle(id, of: film, in: activeEngine)
        }
        refreshPlaybackSound()
    }

    private func selectSubtitle(_ id: String?, of film: NativeFilm, in engine: NativePlaybackEngine) async throws {
        let own = engine == .local ? local.engine.subtitleTracks : audioTracks.subtitleTracks
        let known = id.flatMap { film.known($0, among: own) }
        let choice = id == nil ? .off : known?.choice
        let before = languages
        languages = FilmLanguages(audioLanguage: languages.audioLanguage,
                                  subtitleLanguage: known?.language ?? own.first { $0.id == id }?.language,
                                  subtitleMode: id == nil ? .off : .on)
        let asks = film.choose(choice), turn = film.turn
        do {
            if asks, try await change(film) { return }
            if let drawn = film.start.drawn {
                guard drawn == choice else { throw LocalMediaError.unavailableTrack }
            } else if let id, case .file? = known?.source { try await showFile(id, of: film, turn: turn) }
            else if engine == .local { try local.engine.selectSubtitle(id: id) }
            else { try audioTracks.selectSubtitle(id: id) }
            film.chose()
        } catch PlaybackTransportError.staleAuthority {
            // What replaced this question asks for them too.
            throw PlaybackTransportError.staleAuthority
        } catch {
            // What was shown before goes on, unless the viewer has moved on.
            if self.film === film, film.turn == turn {
                languages = before
                film.kept()
            }
            throw error
        }
    }

    /// How the film plays, for a viewer who looks. Nil while it does not.
    public func filmView() -> NativeFilmView? {
        guard currentMedia != nil, let activeEngine, let film else { return nil }
        return activeEngine == .local ? film.view(local.engine.audioTracks, size: local.engine.videoSize)
            : film.view(audioTracks.audioTracks, size: player.currentItem?.presentationSize ?? .zero)
    }

    /// Returns once the film plays in this quality. It plays on until then, and
    /// goes on as it was when the server has none (`LocalMediaError.refused`,
    /// or `.unavailableTrack` when it does not say why).
    public func chooseQuality(_ quality: FilmQuality) async throws {
        guard currentMedia != nil, lifetime?.isCurrent == true, let film else { throw LocalMediaError.revoked }
        guard film.choose(quality) else { return }
        do { if try await !change(film) { film.kept() } }
        catch let error as LocalMediaError where error != .revoked {
            film.kept()
            throw error
        }
    }

    /// The same for one of the files that can play the title. When nothing comes from it, the server can also answer with
    /// another: the viewer has to hear that it is not the one they picked.
    public func chooseSource(_ file: String) async throws {
        guard currentMedia != nil, lifetime?.isCurrent == true, let film else { throw LocalMediaError.revoked }
        guard film.source != file else { return }
        try film.pick(file)
        do {
            _ = try await change(film)
            guard film.source == file else { throw LocalMediaError.unavailableTrack }
        } catch let error as LocalMediaError where error != .revoked {
            film.kept()
            throw error
        }
    }

    /// Others watch along from here on, or no longer. They have the cut of the title's own file: whoever has another one on
    /// the screen goes on with theirs, at the same place.
    public func watchTogether(_ together: Bool) {
        guard let film, film.watchTogether(together) else { return }
        Task { @MainActor [weak self] in await self?.adapt(film) }
    }

    /// The file that plays, if it is not the title's own. What is known about the times in that one does not hold then.
    public var otherFile: String? { film?.otherFile }

    /// A paused AVPlayer may have no periodic time callback. Opening the
    /// details view can still show a later mute or system volume change.
    public func refreshPlaybackSound() {
        sampleSound(.sound, refresh: true)
    }

    private func sampleSound(_ event: PlaybackDiagnostic.Phase, periodic: Bool = false,
                             inspectionFailed: Bool = false, refresh: Bool = false) {
        guard currentMedia != nil, let engine = activeEngine, lifetime?.isCurrent == true else { return }
        let now = ContinuousClock.now
        if periodic, let lastSoundSample, lastSoundSample.duration(to: now) < .seconds(1) { return }
        if periodic { lastSoundSample = now }
        var sound = playback.sound ?? PlaybackSound()
        media.sampleAudio(into: &sound)
        if engine == .primary {
            sound.muted = player.isMuted
            sound.playerVolumeZero = player.volume == 0
            if inspectionFailed {
                sound.resetTrackEvidence(inspectionFailed: true)
            } else if let item = player.currentItem, inspectedItem === item, inspectingAudio == nil {
                audioTracks.sampleAudio(for: item, into: &sound)
            } else {
                sound.resetTrackEvidence()
            }
        } else {
            local.engine.sampleOutput(into: &sound, counters: periodic ? localLatest : nil)
        }
        let refused = sound.session == .configurationFailed || sound.session == .activationFailed
        guard !(periodic || refresh) || playback.sound != sound else { return }
        if playback.sound != sound { playback.sound = sound }
        PlaybackDiagnostics.shared.report(event, engine: engine, sound: sound,
                                          outcome: refused || inspectionFailed ? .failed : .completed)
    }

    /// The lock screen shares the foreground controller's transport policy.
    /// Only explicit user commands are routed. Corrections use the existing
    /// authorized player methods without feeding another intent back.
    public var routePlaybackCommand: (@MainActor (NativeMediaSession.Command) -> Bool)? {
        get { media.routeUserCommand }
        set {
            media.routeUserCommand = newValue
            if newValue != nil { local.engine.stopPictureInPicture() }
        }
    }

    public func startLocalPictureInPicture() {
        guard storyHold == nil, activeEngine == .local, currentMedia != nil, lifetime?.isCurrent == true,
              media.routeUserCommand == nil else { return }
        local.engine.startPictureInPicture()
    }

    public var onPlaybackSafetyPause: (@MainActor () -> Void)? {
        get { media.onSafetyPause }
        set { media.onSafetyPause = newValue }
    }

    /// System playback requests share channel pause/resume sequencing with
    /// the on-screen transport. Safety pauses still stop audio immediately.
    public var onChannelTransport: (@MainActor (UUID, Bool) -> Void)?

    /// Only the foreground film clock can contribute played intervals. A
    /// discontinuity closes the current interval, even if the next position
    /// would be indistinguishable from ordinary playback.
    public var onStoryObservation: (@MainActor (UUID, NativeMediaSession.Observation?) -> Void)?
    public var onStoryInvalidated: (@MainActor () -> Void)?
    public var onStorySeek: (@MainActor () -> Void)?
    private var storyHold: (token: UUID, attempt: UUID, file: UUID, resume: Bool)?

    private func interruptStory() {
        if let file = currentRequest?.file { onStoryObservation?(file, nil) }
        if storyHold != nil {
            storyHold = nil
            onStoryInvalidated?()
        }
    }

    private func storyPosition(file: UUID) -> UInt64? {
        guard storyHold == nil, foreground, lifetime?.isCurrent == true, let request = currentRequest,
              request.file == file, request.channelLaunchID == nil, currentMedia != nil, activeEngine != nil,
              loading == nil, jump == nil, pendingStartUS == nil, !transport.replacingItem, let observation,
              observation.durationUS.map({ observation.positionUS <= $0 }) ?? true else { return nil }
        let position = observation.positionUS / 1_000
        if !issuedPlay {
            // An explicit paused start can ask for a recap only once the
            // decoder confirms its start. Never promote the resume point to
            // a sample, a play command, or a progress write.
            guard request.storyStart, request.startPaused, !playIntent, !observation.playing,
                  max(position, request.startMS) - min(position, request.startMS) <= 1_000 else { return nil }
        }
        return position
    }

    /// An ambient reading does not acquire a hold, change audio or pause
    /// playback. The attempt also invalidates a late answer after replacement.
    public func pausedStory(file: UUID) -> (attempt: UUID, positionMS: UInt64, captions: String?, audio: String?)? {
        // A pause may stop periodic samples before a new rate arrives.
        // The last observed clock is still the conservative upper bound.
        guard !playIntent, let position = storyPosition(file: file) else { return nil }
        let languages = selectedStoryLanguages()
        return (mediaAttempt, position, languages.captions, languages.audio)
    }

    /// Keep the original item, play intent, tracks and position in place.
    /// Opening the panel is not a watch-progress command.
    public func holdForStory(file: UUID) -> (token: UUID, positionMS: UInt64)? {
        guard let position = storyPosition(file: file) else { return nil }
        let token = UUID()
        onStoryObservation?(file, nil)
        storyHold = (token, mediaAttempt, file, playIntent)
        playIntent = false
        media.cancelAutomaticResume()
        if activeEngine == .local { local.engine.pause() } else { transport.pause() }
        publishPlayback()
        return (token, position)
    }

    public func ownsStoryHold(_ token: UUID) -> Bool {
        guard let hold = storyHold else { return false }
        return token == hold.token && hold.attempt == mediaAttempt && hold.file == currentRequest?.file
            && foreground && lifetime?.isCurrent == true && currentMedia != nil && activeEngine != nil
            && loading == nil && !playIntent && !transport.replacingItem && currentRequest?.channelLaunchID == nil
    }

    /// Only the tracks selected on this installation count. A remembered
    /// language from another film need not be available on the current one.
    public func storyLanguages(_ token: UUID) -> (captions: String?, audio: String?) {
        guard ownsStoryHold(token) else { return (nil, nil) }
        return selectedStoryLanguages()
    }

    private func selectedStoryLanguages() -> (captions: String?, audio: String?) {
        let sound = activeEngine == .local ? local.engine.audioTracks : audioTracks.audioTracks
        let own = activeEngine == .local ? local.engine.subtitleTracks : audioTracks.subtitleTracks
        let shown = (film?.menu(own) ?? own).first(where: \.selected)
        let captions = shown.flatMap { film?.known($0.id, among: own)?.language ?? $0.language }
        return (captions, sound.first(where: \.selected)?.language)
    }

    public func activateStoryAudio(_ token: UUID) -> Bool {
        guard ownsStoryHold(token), media.activateForPlayback() else { return false }
        // The shared audio session is live, but lock-screen/interruption
        // policy must still see the installed film as explicitly paused.
        media.cancelAutomaticResume()
        return true
    }

    public func endStoryHold(_ token: UUID, resume: Bool) {
        guard let hold = storyHold, token == hold.token else { return }
        let play = resume && hold.resume && ownsStoryHold(token)
        storyHold = nil
        if play { self.resume() } else { media.cancelAutomaticResume() }
    }

    private func mediaCommand(_ value: NativeMediaSession.Command) {
        guard let launch = currentRequest?.channelLaunchID ?? parked?.request.channelLaunchID else {
            command(value)
            return
        }
        switch value {
        case .pause:
            command(.pause)
            onChannelTransport?(launch, false)
        case .play:
            onChannelTransport?(launch, true)
        case .seek:
            command(value)
        }
    }

    public func pause() {
        media.cancelAutomaticResume()
        command(.pause)
    }
    public func resume() {
        media.userRequestedPlayback()
        command(.play)
    }
    public func seek(seconds: Double) { command(.seek(seconds: seconds)) }
    public func seekForSynchronization(seconds: Double) {
        command(.seek(seconds: seconds), precise: true)
    }

    /// Changing speed cannot activate audio, start a paused player or outlive
    /// the installation it belongs to. Both engines start via playActiveEngine.
    public func setPlaybackRate(_ rate: Float) {
        guard (0.5...2).contains(rate), currentMedia != nil, lifetime?.isCurrent == true,
              let activeEngine else { return }
        if playback.rate != rate { interruptStory() }
        switch activeEngine {
        case .primary:
            player.defaultRate = rate
            if playIntent && player.rate > 0 && player.rate != rate { player.rate = rate }
        case .local:
            local.engine.setRate(rate)
        }
        if playback.rate != rate { playback.rate = rate }
    }

    public func setSynchronizationGain(_ gain: Float) {
        guard (0...1).contains(gain), currentMedia != nil, lifetime?.isCurrent == true,
              let activeEngine else { return }
        switch activeEngine {
        case .primary:
            if gain != 1 && primaryVolume == nil { primaryVolume = player.volume }
            if let primaryVolume { player.volume = primaryVolume * gain }
            if gain == 1 { primaryVolume = nil }
        case .local:
            local.engine.setGain(gain)
        }
    }

    private func command(_ command: NativeMediaSession.Command, precise: Bool = false) {
        interruptStory()
        stopBroadcast()
        endExcerpt()
        wake() // a remote command can be the first thing a suspended process does
        redialIfPending()
        if currentMedia == nil, parked != nil {
            if command == .play { resumeParked() }
            return
        }
        // Without a current item there is nothing to command; an access lapse
        // is the deadline timer's to handle, not a stray button's.
        guard currentMedia != nil, lifetime?.isCurrent == true else { return }
        if connection.profile?.direct == true, !PlaybackCookieLease.systemProxyIsDisabled() {
            mediaStopped(.proxyIsolation)
            return
        }
        switch command {
        case .play:
            guard media.activateForPlayback() else {
                playIntent = false
                if activeEngine == .local { local.engine.pause() } else { transport.pause() }
                publishPlayback()
                return
            }
            do { try playActiveEngine() } catch { park(); return }
        case .pause:
            playIntent = false
            if activeEngine == .local { local.engine.pause() } else { transport.pause() }
            checkpoint()
            reportProgress()
        case .seek(let seconds):
            guard seconds.isFinite, seconds >= 0, seconds * 1_000_000 < Double(UInt64.max) else { return }
            onStorySeek?()
            jump = (from: observation?.positionUS ?? 0, to: UInt64(seconds * 1_000_000))
            if activeEngine == .local {
                timeline.seekingLocal(to: seconds)
                if pendingStartUS != nil {
                    pendingStartUS = UInt64(seconds * 1_000_000)
                    // The follower owns its settling window and retry policy.
                    startSeekRepeated = precise
                }
                do { try local.engine.seek(seconds: seconds) } catch {
                    timeline.finishLocalSeek(.failed)
                    park()
                    return
                }
            } else {
                let target = CMTime(seconds: seconds, preferredTimescale: 1000)
                let tolerance: CMTime = precise ? .zero : .positiveInfinity
                let done = timeline.seekingPrimary()
                let initial = player.currentItem.map { ObjectIdentifier($0) }
                player.seek(to: target, toleranceBefore: tolerance, toleranceAfter: tolerance) { [weak self] finished in
                    Task { @MainActor [weak self] in
                        guard let self, self.lifetime?.isCurrent == true, let current = self.player.currentItem,
                              ObjectIdentifier(current) == initial else { done?(false); return }
                        done?(finished)
                        if finished, self.film?.start.stream != nil { self.audioTracks.wentBack(to: self.player.currentTime().seconds) }
                    }
                }
            }
        }
        publishPlayback()
    }
    private func observed(_ value: NativeMediaSession.Observation) {
        guard lifetime?.isCurrent == true, currentMedia != nil else { return }
        if let request = currentRequest, request.channelLaunchID == nil {
            let eligible = issuedPlay && playIntent && value.playing && foreground && loading == nil
                && !transport.replacingItem && jump == nil && pendingStartUS == nil && storyHold == nil
            onStoryObservation?(request.file, eligible ? value : nil)
        }
        // The zero clock of an item that replaces another is no place in the film.
        if !transport.replacingItem {
            observation = value
            if let from = jump?.from, max(from, value.positionUS) - min(from, value.positionUS) > 1_000_000 { jump = nil }
        }
        sampleSound(.sound, periodic: true)
        if issuedPlay, value.playing {
            progress.observedPlaying()
            if let id = currentRequest?.channelLaunchID, pendingStartUS == nil, !transport.replacingItem {
                let duration = value.durationUS.map { $0 / 1_000 }.flatMap { $0 > 0 ? $0 : nil }
                channelPosition = NativeChannelPosition(id: id, positionMS: value.positionUS / 1_000,
                                                        durationMS: duration, ended: false)
            }
        }
        if value.playing, activeEngine == .primary {
            film?.played = true
            if missesPicture() { recover(.primary, .video); return }
        }
        notePlayback()
        // Position belongs to the observable playback state. Routing it
        // through onChange also reevaluated the entire signed-in session.
        publishPlayback()
        guard storyHold == nil else { return }
        if value.observedAtContinuousUS >= lastCheckpointUS + 5_000_000 { checkpoint() }
        if value.playing, value.observedAtContinuousUS >= lastProgressUS + progressCadenceUS
            || (progress.needsChannelStart && pendingStartUS == nil && jump == nil && !transport.replacingItem) {
            reportProgress()
        }
    }

    private func reportProgress(_ terminal: ViewingTerminal = .heartbeat) {
        if let id = currentRequest?.channelLaunchID {
            if (channelPosition?.id == id || terminal == .eof), let sample = progressSample(terminal) {
                channelPosition = NativeChannelPosition(id: id, positionMS: UInt64(sample.positionMS),
                                                        durationMS: sample.durationMS.map { UInt64($0) }, ended: terminal == .eof)
            }
            lastProgressUS = HostClock.sample().continuousUS
            return
        }
        do {
            if try progress.report(progressSample(terminal), terminal: terminal) {
                lastProgressUS = HostClock.sample().continuousUS
            }
        } catch NativeRequestError.stale {
            // A retired grant cannot be used for a new observation.
            progress.reset()
        } catch {
            // Do not advance the viewing sequence or send uncommitted work.
            // Bound repeated failures to the normal playback cadence.
            lastProgressUS = HostClock.sample().continuousUS
            session.writeIssue = .storageUnavailable
        }
    }

    /// Ignore replacement clocks and decoder observations before a start
    /// seek lands. A parked close can use the last confirmed sample.
    private func progressSample(_ terminal: ViewingTerminal) -> NativePlaybackProgress.Sample? {
        guard issuedPlay, currentRequest != nil, lifetime?.isCurrent == true, !transport.replacingItem,
              pendingStartUS == nil else { return nil }
        if activeEngine == .local {
            guard observation != nil || terminal == .eof else { return nil }
            return .init(positionUS: observation?.positionUS ?? localLatest?.positionUS ?? 0,
                         durationUS: observation?.durationUS ?? localLatest?.durationUS, terminal: terminal)
        }
        let position = player.currentTime().seconds
        let duration = player.currentItem?.duration.seconds ?? .nan
        let limit = Double(UInt64.max) / 1_000_000
        let positionUS = position.isFinite && position >= 0 && position < limit ? UInt64(position * 1_000_000) : nil
        let durationUS = duration.isFinite && duration > 0 && duration < limit ? UInt64(duration * 1_000_000) : nil
        guard positionUS != nil || terminal == .eof else { return nil }
        return .init(positionUS: positionUS ?? 0, durationUS: durationUS ?? observation?.durationUS, terminal: terminal)
    }

    /// Wait for the current drain, including a terminal sample's receipt
    /// when reachable. Deferred work remains durable across close and restart.
    public func progressWritten() async {
        await writes.pump.drained()
    }
    private func checkpoint() {
        guard currentRequest?.channelLaunchID == nil, issuedPlay, let lease = lifetime, lease.isCurrent, let permit = cachePermit, let media = currentMedia,
              !transport.replacingItem, pendingStartUS == nil else { return }
        let position: Double
        let duration: Double
        if activeEngine == .local {
            // The decoder's own observation, never AVPlayer's idle clock.
            guard let observation else { return }
            position = Double(observation.positionUS) / 1_000_000
            duration = observation.durationUS.map { Double($0) / 1_000_000 } ?? .nan
        } else {
            position = player.currentTime().seconds
            duration = player.currentItem?.duration.seconds ?? .nan
        }
        guard position.isFinite, position >= 0, position < Double(UInt64.max / 1000) else { return }
        let durationMS = duration.isFinite && duration > 0 && duration < Double(UInt64.max / 1000) ? UInt64(duration * 1000) : nil
        let saved = Checkpoint(positionMS: UInt64(position * 1000), durationMS: durationMS)
        lastCheckpointUS = HostClock.sample().continuousUS
        let earlier = checkpointTask
        checkpointTask = Task { @MainActor [weak self] in
            // Writes land in the order they were observed: an earlier one still
            // in flight must never overwrite this later position.
            await earlier?.value
            guard let self else { return }
            do {
                try Task.checkCancellation()
                try lease.requireCurrent()
                try await self.cache.write(JSONEncoder().encode(saved), name: media.uuidString, permit: permit)
            } catch {
                if lease.isCurrent, !Task.isCancelled { self.notify("Could not save playback position") }
            }
        }
    }
    /// Returns once every checkpoint taken so far has been written or dropped.
    func checkpointsWritten() async {
        await checkpointTask?.value
    }
}
#endif

#if os(iOS)
extension NativeAuthorityOwner {
    /// A catalog resource has its own observer and position writer. Keep the
    /// ordinary engine, parked item and journal untouched. Retire this media
    /// session synchronously with the owner or before ordinary playback.
    public func bindCatalogMedia(_ proposed: NativeMediaSession, for identity: NativeSessionIdentity,
                                 until deadline: UInt64, video: Bool, localDecoder: Bool = false) throws {
        let now = HostClock.sample().continuousUS
        guard session.state.identity == identity, nativelyVerified, let verifiedDeadline,
              currentMedia == nil, loading == nil, parked == nil, requested == nil, media.routeUserCommand == nil,
              (catalogMedia == nil || catalogMedia === proposed),
              min(verifiedDeadline, deadline) > now else { throw NativeRequestError.stale }
        stopBroadcast()
        if catalogMedia == nil {
            try proposed.start(observeSystemEvents: platformEvents)
            media.removeRemoteCommands()
            proposed.onMediaServicesReset = { [weak proposed] in proposed?.revoke() }
            catalogMedia = proposed
        }
        // A bounded range proves the particular part is still admitted.
        // It can shorten the verified session's deadline, never extend it.
        proposed.audioOnly = !video
        proposed.authorize(title: proposed.listeningTitle ?? (video ? "Video" : "Audio"),
                           validUntilContinuousUS: min(verifiedDeadline, deadline, now + 7_000_000),
                           observationSource: localDecoder ? .localDecoder : .avPlayer)
    }

    /// A saved copy has no authenticated transport. Recover the device
    /// key only for this selected, remembered, full login. This cannot
    /// publish a connection, cache permit, remote controller or bearer.
    private var savedScope: SessionVault.Scope? {
        guard let selected, let account = selected.account, !stopping, !endingSession,
              signingOut == nil else { return nil }
        switch session.state {
        case .ready(let identity):
            guard identity.scope == .full, identity.account == account else { return nil }
        case .failed(let failure):
            guard failure.recoversAutomatically || failure == .localNetworkDenied else { return nil }
        case .idle, .connecting: break
        default: return nil
        }
        return .init(server: selected.server, account: account)
    }

    public func permitsSavedMedia(_ key: SessionVault.SavedLogin) -> Bool {
        guard savedScope == key.scope else { return false }
        if let login = credential {
            guard login.scope == .full, login.loginGeneration == key.generation else { return false }
        }
        if let identity = session.state.identity {
            return identity.loginGeneration == key.generation && identity.access.serverId == key.server
        }
        return true
    }

    public func savedLogin(create: Bool = false) async throws -> SessionVault.SavedLogin? {
        guard let scope = savedScope else { return nil }
        let fresh = session.state.identity
        if create && (!nativelyVerified || fresh?.scope != .full) { throw NativeRequestError.stale }
        let saved = try await vault.savedLogin(scope: scope, createFor: create ? fresh?.access.serverId : nil,
                                               generation: fresh?.loginGeneration)
        guard let saved, permitsSavedMedia(saved) else { return nil }
        return saved
    }

    /// A short renewable local deadline bounds already-buffered samples.
    /// This is never passed to the network or the ordinary media engine.
    public func bindSavedMedia(_ proposed: NativeMediaSession, key: SessionVault.SavedLogin,
                               title: String, until deadline: UInt64, video: Bool, localDecoder: Bool = false) throws {
        let now = HostClock.sample().continuousUS
        guard permitsSavedMedia(key), currentMedia == nil, loading == nil, parked == nil,
              requested == nil, media.routeUserCommand == nil, deadline > now,
              catalogMedia == nil || (catalogMedia === proposed && savedMediaLogin == key.id)
        else { throw NativeRequestError.stale }
        stopBroadcast()
        if catalogMedia == nil {
            try proposed.start(observeSystemEvents: platformEvents)
            media.removeRemoteCommands()
            proposed.onMediaServicesReset = { [weak proposed] in proposed?.revoke() }
            catalogMedia = proposed
            savedMediaLogin = key.id
        }
        proposed.audioOnly = !video
        proposed.authorize(title: title, validUntilContinuousUS: min(deadline, now + 7_000_000),
                           observationSource: localDecoder ? .localDecoder : .avPlayer)
    }

    public func activateSavedAudio(_ current: NativeMediaSession, key: SessionVault.SavedLogin) -> Bool {
        permitsSavedMedia(key) && savedMediaLogin == key.id && catalogMedia === current && current.activateForPlayback()
    }

    public func activateCatalogAudio(_ current: NativeMediaSession) -> Bool {
        nativelyVerified && catalogMedia === current && current.activateForPlayback()
    }

    public func endCatalogMedia(_ current: NativeMediaSession) {
        if catalogMedia === current { releaseCatalogMedia() }
    }

    private func releaseCatalogMedia() {
        guard let ending = catalogMedia else { return }
        catalogMedia = nil
        savedMediaLogin = nil
        ending.stop()
        if platformEvents && !stopping { media.registerRemoteCommands() }
    }
}
#endif
