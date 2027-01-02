import AVFoundation
import Foundation
import Observation
import UIKit
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient
@testable import FerrexFoundation

/// The owner's playback, scripted: plays are recorded and the test moves the
/// phase and position as the owner would publish them.
@MainActor
@Observable
final class FakePlaybackOwner: PlaybackOwnerPort {
    var phase: NativePlaybackState.Phase = .idle
    var engine: NativePlaybackEngine?
    var position: PlaybackPosition?
    var channelPosition: NativeChannelPosition?
    @ObservationIgnored var episodeSequence: [String]?
    @ObservationIgnored var episodeStops: [String] = []
    var episodeMarkers: [EpisodeMarker] = []
    var sound: PlaybackSound?
    var readiness: PlaybackReadiness?
    func primaryDisplayReady(_ item: AVPlayerItem) {}
    func refreshPlaybackSound() {}
    var substrateReady = true
    @ObservationIgnored private(set) var looks = 0
    func lookForServer() { looks += 1 }
    let player = AVPlayer()
    let localSurface = UIView()
    var localVideoSize: CGSize = .zero
    let localPictureInPictureAvailable = false
    func startLocalPictureInPicture() {}
    func playbackTracks() async throws -> NativePlaybackTracks { throw LocalMediaError.unavailableTrack }
    func selectTrack(_ choice: NativePlaybackTracks.Selection, generation: UUID) async throws { throw LocalMediaError.unavailableTrack }
    let note: String? = nil
    @ObservationIgnored var film: NativeFilmView?
    func filmView() -> NativeFilmView? { film }
    func chooseQuality(_ quality: FilmQuality) async throws { throw LocalMediaError.unavailableTrack }
    @ObservationIgnored private(set) var chosenSources: [String] = []
    func chooseSource(_ file: String) async throws { chosenSources.append(file) }
    @ObservationIgnored private(set) var together: [Bool] = []
    func watchTogether(_ together: Bool) { self.together.append(together) }
    @ObservationIgnored var otherFile: String?
    @ObservationIgnored var offer: FilmSource?
    @ObservationIgnored private(set) var receivedTap = false
    @ObservationIgnored private(set) var plays: [NativePlaybackRequest] = []
    @ObservationIgnored var playError: (any Error)?
    @ObservationIgnored private(set) var stops = 0
    @ObservationIgnored private(set) var pauses = 0
    @ObservationIgnored private(set) var resumes = 0
    @ObservationIgnored private(set) var seeks: [Double] = []

    func play(_ request: NativePlaybackRequest, tap: PlaybackDiagnostics.Span?) async throws {
        receivedTap = tap != nil
        plays.append(request)
        if let playError { throw playError }
        engine = .primary
        phase = .loading
    }
    func stopPlayback() {
        stops += 1
        engine = nil
        position = nil
        phase = .idle
    }
    /// Holds `progressWritten()` until `answerProgress()`, as a write in flight.
    @ObservationIgnored var holdProgress = false
    @ObservationIgnored private var progressWaiters: [CheckedContinuation<Void, Never>] = []
    func progressWritten() async {
        guard holdProgress else { return }
        await withCheckedContinuation { progressWaiters.append($0) }
    }
    func answerProgress() {
        holdProgress = false
        let waiters = progressWaiters
        progressWaiters.removeAll()
        for waiter in waiters { waiter.resume() }
    }
    func pause() { pauses += 1 }
    func resume() { resumes += 1 }
    func seek(seconds: Double) { seeks.append(seconds) }
    func seekForSynchronization(seconds: Double) { seeks.append(seconds) }
    var localClock: LocalPlaybackClock?
    var rate: Float = 1
    var gain: Float = 1
    func setRate(_ rate: Float) { self.rate = rate }
    func setSynchronizationGain(_ gain: Float) { self.gain = gain }
    @ObservationIgnored var watchesPictures = false
    /// What the screen shows at the present position.
    @ObservationIgnored var screen: (@MainActor (Double) -> PlaybackFrame?)?
    /// Where a jump takes the film, in seconds, before it is there.
    @ObservationIgnored var jump: Double?
    var placeMS: UInt64? { (jump ?? position?.seconds).map { UInt64(max(0, $0) * 1_000) } }
    func displayedFrame() -> PlaybackFrame? {
        guard watchesPictures, engine != nil, let position else { return nil }
        return screen?(position.seconds)
    }
    @ObservationIgnored var playedFilm: NativePlayedFilm?
    @ObservationIgnored private(set) var excerpts: [FakeExcerpt] = []
    @ObservationIgnored var excerptError: (any Error)?
    func openExcerpt(of played: NativePlayedFilm, fromMS start: UInt64, lengthMS: UInt64) throws -> any CutExcerpt {
        if let excerptError { throw excerptError }
        excerpts.append(FakeExcerpt(file: played.file, fromMS: start, lengthMS: lengthMS))
        return excerpts[excerpts.count - 1]
    }
}

/// A few seconds once more, scripted like the owner's playback.
@MainActor
@Observable
final class FakeExcerpt: CutExcerpt {
    let file: UUID
    let fromMS: UInt64
    let lengthMS: UInt64
    var phase = NativeExcerpt.Phase.opening
    var elapsedMS: UInt64 = 0
    var pictured = false
    private(set) var stops = 0

    init(file: UUID, fromMS: UInt64, lengthMS: UInt64) {
        self.file = file
        self.fromMS = fromMS
        self.lengthMS = lengthMS
    }

    func pause() { phase = .paused }
    func resume() { phase = .playing }
    func stop() {
        stops += 1
        phase = .ended
    }
}

/// The shell's playback layer: opens one layer per launch unless told the
/// caller's frame is gone.
@MainActor
final class FakeLayerHost: PlaybackLayerHost {
    var callerOnTop = true
    private(set) var started: [CallerToken?] = []
    private(set) var ended: [OpId] = []
    private var next: OpId = 0

    func playStarted(caller: CallerToken?) -> OpId? {
        started.append(caller)
        guard callerOnTop else { return nil }
        next += 1
        return next
    }
    func playbackEnded(_ op: OpId) { ended.append(op) }
}

@MainActor
@Observable
final class FakePlayerReadiness: DetailReadinessProviding {
    var readiness = FakePlayerReadiness.online
    static let online = Readiness(networkActions: true, networkMessage: nil, substrate: true)
    static let offline = Readiness(networkActions: false, networkMessage: "No connection to Ferrex", substrate: true)
}

/// A controller over the fakes, signed in as the corpus account.
@MainActor
struct PlayerHarness {
    let owner: FakePlaybackOwner
    let layers: FakeLayerHost
    let readiness: FakePlayerReadiness
    let server: FakeJSONServer
    let controller: PlayerController

    init(records: (any DetailRecordSource)? = nil, preferences: (any FerrexPreferenceStore)? = nil) {
        let owner = FakePlaybackOwner()
        let layers = FakeLayerHost()
        let readiness = FakePlayerReadiness()
        let server = FakeJSONServer()
        self.owner = owner
        self.layers = layers
        self.readiness = readiness
        self.server = server
        controller = PlayerController(owner: owner, readiness: readiness,
                                      send: { request in try await server.send(request) },
                                      clock: FixedPlayerClock(), layers: layers, records: records,
                                      preferences: preferences)
        controller.cut.pace = .init(episode: .milliseconds(40), film: .milliseconds(80), patience: .milliseconds(60),
                                    offer: .milliseconds(120), reload: .milliseconds(200), look: .milliseconds(15))
        controller.follow(.ready(Self.scope()))
    }

    static func scope(epoch: UInt64 = 1, account: String = CorpusSession.account) -> ShellAccountScope {
        let identity = CorpusSession.identity()
        let authority = Authority(account: account, server: identity.authority.server, epoch: epoch,
                                  corpusRevision: identity.authority.corpusRevision)
        return ShellAccountScope(session: NativeSessionIdentity(authority: authority, access: identity.access,
                                                                deviceID: identity.deviceID,
                                                                deviceSessionID: identity.deviceSessionID),
                                 loginGeneration: .unexposed)
    }

    /// The watch fixtures' item (`media_progress/*`), an episode.
    static let item = LibraryFixtures.id(0x401)
    static let file = LibraryFixtures.id(0x921)
    static let caller = CallerToken(frame: 7, visit: 3, epoch: 1)

    static func request(start: StartRequest = .saved, progress: ProgressFact = .absent) -> DetailPlayRequest {
        DetailPlayRequest(
            target: .media(media: item, progress: progress),
            subject: DetailPlaybackSubject(media: item, kind: .episode, library: CorpusSession.shows,
                                           file: DetailPlaybackFile(id: file, fileName: "Severance S01E03.mkv",
                                                                    videoCodec: "h264", audioCodec: "dca",
                                                                    colorTransfer: nil, durationSeconds: 3_300)),
            start: start, mpv: false, caller: caller, title: "In Perpetuity")
    }
}

/// Files that can play one title, the first of them playing.
@MainActor
enum SourceSample {
    static let olive = FilmSource(file: LibraryFixtures.id(0xb01), name: "Aunt Olive", cut: "Director's cut, 1 h 56 min",
                                  about: "4K HDR · HEVC · 62 Mb/s", plays: true)
    static let bob = FilmSource(file: LibraryFixtures.id(0xb02), name: "Uncle Bob", cut: "1 h 57 min",
                                about: "720p · H.264", trouble: "Does not answer")
    static let here = FilmSource(file: PlayerHarness.file, name: "This server", about: "")
    static let all = [olive, bob, here]
    static let film = NativeFilmView(details: [], scale: nil, sources: all)
}

struct FixedPlayerClock: PresentationClock {
    func now() -> Now { Now(monoUs: 1_000_000, unixMs: 1_700_000_000_000) }
}

/// Waits for the controller's tasks (progress reads, the owner's play, owner
/// observation) to run.
@MainActor
func playerEventually(_ description: String = "the player did not settle", seconds: Double = 3,
                _ predicate: @MainActor () -> Bool) async throws {
    let deadline = ContinuousClock.now.advanced(by: .milliseconds(Int(seconds * 1000)))
    while ContinuousClock.now < deadline {
        if predicate() { return }
        try await Task.sleep(for: .milliseconds(10))
    }
    if !predicate() { throw PlayerTestTimeout(description: description) }
}

struct PlayerTestTimeout: Error, CustomStringConvertible {
    let description: String
}
