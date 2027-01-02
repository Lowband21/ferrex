import AVFoundation
import Foundation
import Observation
import UIKit
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

/// The owner's observed position as the player shows it, in seconds.
struct PlaybackPosition: Hashable, Sendable {
    var seconds: Double
    var duration: Double?
    var playing: Bool
}

/// The last clock event from the current local decoder. The overlay's
/// lower-frequency progress observation is not an alignment sample.
struct LocalPlaybackClock {
    let observedUS: UInt64
    let positionUS: UInt64
    let playing: Bool
    let rate: Double
    var uncertaintyUS: UInt64 = 1_000
}

/// `NativeAuthorityOwner`'s playback as the player uses it, behind a protocol
/// so the player runs on fakes (client tests never touch the network or
/// `NativeAuthorityOwner.start`). Reads go through the owner's observable
/// `playback` state, so view bodies and `withObservationTracking` follow it.
@MainActor
protocol PlaybackOwnerPort: AnyObject {
    var phase: NativePlaybackState.Phase { get }
    /// The engine of the loaded item: AVPlayer's surface is `player`, the
    /// local decoder's `localSurface`.
    var engine: NativePlaybackEngine? { get }
    var position: PlaybackPosition? { get }
    var channelPosition: NativeChannelPosition? { get }
    var episodeSequence: [String]? { get }
    var episodeMarkers: [EpisodeMarker] { get }
    var sound: PlaybackSound? { get }
    var readiness: PlaybackReadiness? { get }
    func primaryDisplayReady(_ item: AVPlayerItem)
    func refreshPlaybackSound()
    /// Playback can be admitted now (permits bound to a verified grant, a route).
    var substrateReady: Bool { get }
    /// Somebody waits for the server: find out now whether it is back, and not when the next check is due.
    func lookForServer()
    var player: AVPlayer { get }
    var localSurface: UIView { get }
    var localVideoSize: CGSize { get }
    var localPictureInPictureAvailable: Bool { get }
    func startLocalPictureInPicture()
    func playbackTracks() async throws -> NativePlaybackTracks
    func selectTrack(_ choice: NativePlaybackTracks.Selection, generation: UUID) async throws
    /// A few words where the server converts what plays.
    var note: String? { get }
    /// Changes from one moment to the next, and does not say when.
    func filmView() -> NativeFilmView?
    func chooseQuality(_ quality: FilmQuality) async throws
    /// Another of the files in `filmView()`, by its name there.
    func chooseSource(_ file: String) async throws
    /// A room has begun around what plays, or is over.
    func watchTogether(_ together: Bool)
    /// The file that plays, if it is not the one that was asked for. Times that are known from that one do not hold.
    var otherFile: String? { get }
    /// Once the server has refused a title: what would play it if the viewer agreed.
    var offer: FilmSource? { get }
    func play(_ request: NativePlaybackRequest, tap: PlaybackDiagnostics.Span?) async throws
    func stopPlayback()
    /// Waits for eligible progress attempts. Offline work remains queued.
    func progressWritten() async
    func pause()
    func resume()
    func seek(seconds: Double)
    func seekForSynchronization(seconds: Double)
    var localClock: LocalPlaybackClock? { get }
    var rate: Float { get }
    func setRate(_ rate: Float)
    func setSynchronizationGain(_ gain: Float)
    /// Episodes after which only the viewer goes on.
    var episodeStops: [String] { get }
    /// Pictures are only handed out while somebody may want to look back at them.
    var watchesPictures: Bool { get set }
    /// The one on the screen now, if there is one to trust.
    func displayedFrame() -> PlaybackFrame?
    /// Where the item is, or where a jump takes it.
    var placeMS: UInt64? { get }
    /// What played to its end last, until something else is opened.
    var playedFilm: NativePlayedFilm? { get }
    /// A few seconds of that once more, beside a paused item or after the last one.
    func openExcerpt(of played: NativePlayedFilm, fromMS start: UInt64, lengthMS: UInt64) throws -> any CutExcerpt
}

extension PlaybackOwnerPort {
    var channelPosition: NativeChannelPosition? { nil }
    var episodeSequence: [String]? { nil }
    var episodeMarkers: [EpisodeMarker] { [] }
}

/// The live port over the product session's owner (`LiveSessionRuntime.owner`).
@MainActor
final class LivePlaybackOwner: PlaybackOwnerPort {
    let owner: NativeAuthorityOwner

    init(owner: NativeAuthorityOwner) {
        self.owner = owner
    }

    var phase: NativePlaybackState.Phase { owner.playback.phase }
    var channelPosition: NativeChannelPosition? { owner.channelPosition }
    var episodeSequence: [String]? { owner.episodeSequence }
    var episodeMarkers: [EpisodeMarker] { owner.episodeMarkers }
    var engine: NativePlaybackEngine? { owner.playback.engine }
    var sound: PlaybackSound? { owner.playback.sound }
    var readiness: PlaybackReadiness? { owner.playback.readiness }
    func primaryDisplayReady(_ item: AVPlayerItem) { owner.primaryDisplayReady(item) }
    func refreshPlaybackSound() { owner.refreshPlaybackSound() }
    var position: PlaybackPosition? {
        owner.playback.observation.map {
            PlaybackPosition(seconds: Double($0.positionUS) / 1_000_000,
                             duration: $0.durationUS.map { Double($0) / 1_000_000 }, playing: $0.playing)
        }
    }
    var substrateReady: Bool { owner.playback.substrateReady }
    func lookForServer() { owner.lookForServer() }
    var player: AVPlayer { owner.player }
    var localSurface: UIView { owner.localSurface }
    var localVideoSize: CGSize { owner.localVideoSize }
    var localPictureInPictureAvailable: Bool { owner.playback.localPictureInPictureAvailable }
    func startLocalPictureInPicture() { owner.startLocalPictureInPicture() }
    func playbackTracks() async throws -> NativePlaybackTracks { try await owner.playbackTracks() }
    func selectTrack(_ choice: NativePlaybackTracks.Selection, generation: UUID) async throws {
        try await owner.selectTrack(choice, generation: generation)
    }
    var note: String? { owner.playback.note }
    func filmView() -> NativeFilmView? { owner.filmView() }
    func chooseQuality(_ quality: FilmQuality) async throws { try await owner.chooseQuality(quality) }
    func chooseSource(_ file: String) async throws { try await owner.chooseSource(file) }
    func watchTogether(_ together: Bool) { owner.watchTogether(together) }
    var otherFile: String? { owner.otherFile }
    var offer: FilmSource? { owner.playback.offer }
    func play(_ request: NativePlaybackRequest, tap: PlaybackDiagnostics.Span?) async throws { try await owner.play(request, tap: tap) }
    func stopPlayback() { owner.stopPlayback() }
    func progressWritten() async { await owner.progressWritten() }
    func pause() { owner.pause() }
    func resume() { owner.resume() }
    func seek(seconds: Double) { owner.seek(seconds: seconds) }
    func seekForSynchronization(seconds: Double) { owner.seekForSynchronization(seconds: seconds) }
    var localClock: LocalPlaybackClock? {
        owner.localSynchronizationObservation.map {
            LocalPlaybackClock(observedUS: $0.observedAtContinuousUS, positionUS: $0.positionUS,
                               playing: $0.playing, rate: $0.rate, uncertaintyUS: $0.timingUncertaintyUS)
        }
    }
    var rate: Float { owner.playback.rate }
    func setRate(_ rate: Float) { owner.setPlaybackRate(rate) }
    func setSynchronizationGain(_ gain: Float) { owner.setSynchronizationGain(gain) }
    var episodeStops: [String] { owner.episodeStops }
    var watchesPictures: Bool {
        get { owner.watchesPictures }
        set { owner.watchesPictures = newValue }
    }
    func displayedFrame() -> PlaybackFrame? { owner.displayedFrame() }
    var placeMS: UInt64? { owner.placeMS }
    var playedFilm: NativePlayedFilm? { owner.playedFilm }
    func openExcerpt(of played: NativePlayedFilm, fromMS start: UInt64, lengthMS: UInt64) throws -> any CutExcerpt {
        try owner.openExcerpt(of: played, fromMS: start, lengthMS: lengthMS)
    }
}

/// The shell's playback layer as the player drives it (Rust's `PlayStarted`
/// and `PlaybackEnded`, D15).
@MainActor
protocol PlaybackLayerHost: AnyObject {
    /// Opens the playback layer over the frame `caller` names; nil when that
    /// frame is no longer on top.
    func playStarted(caller: CallerToken?) -> OpId?
    func playbackEnded(_ op: OpId)
}

extension PhoneShellModel: PlaybackLayerHost {}

/// Says that a playback closed, so a visible detail page reads its watch
/// state again (it shows the new resume point, or Watched).
@MainActor
@Observable
final class PlaybackChanges: DetailChangeSignal {
    @ObservationIgnored weak var session: NativeSession?
    private var closes: UInt64 = 0
    var revision: UInt64 { closes &+ (session?.watchRevision ?? 0) }

    func bump() { closes &+= 1 }
}
