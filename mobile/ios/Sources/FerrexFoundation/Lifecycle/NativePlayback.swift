import Foundation
#if os(iOS)
import Observation
import FerrexConnectFfi
import FerrexPresentationCore
#endif

/// Why the chosen item stopped while the session stayed ready
/// (`NativeAuthorityOwner.playbackStop`). None of these is a loss of session
/// authority: the session, its route and its caches are untouched, and playing
/// the item again resumes at its last checkpoint. An authority loss (sign-out,
/// another account or server) ends the session instead, and clears this.
public enum NativePlaybackStop: Equatable, Sendable {
    /// Released while it could not continue, and still offered: its media grant
    /// lapsed (for example while the app was suspended), the route was dialed
    /// again after a suspension, a token rotation withdrew its credential, or
    /// the system reset its media services. It stays on the lock screen,
    /// paused, and Play (in the app with `resume()`, or on the lock screen)
    /// loads it again at its position. In the background the paused grace
    /// still applies.
    case parked
    /// The item's media grant lapsed and it could not be offered again.
    case grantLapsed
    /// The stream failed after primary playback began or local playback showed pictures.
    case streamFailed
    /// The engine failed before reaching its playback fallback threshold.
    case unplayable(engine: NativePlaybackEngine)
    /// Nothing on this device shows the film, in whatever form, or it takes
    /// more than the viewer allows. The server's sentence for them, which names
    /// formats and speeds only. `again`: some of it has played, so another try
    /// may help.
    case refused(String, again: Bool)
    /// Paused in the background for longer than the paused grace (ten minutes,
    /// as Android's playback service): released for good.
    case pausedTooLong
    /// A system proxy is configured while the direct route is in use: media to
    /// its loopback address cannot be kept away from the proxy, so it stopped.
    /// Play again once the proxy is off; `play` refuses with
    /// `PlaybackTransportError.proxyIsolationUnavailable` until then.
    case proxyIsolation
}

/// The engine that plays an item: the platform player (AVPlayer), or the
/// bundled local decoder over the original source bytes.
public enum NativePlaybackEngine: String, Equatable, Encodable, Sendable {
    case primary
    case local
}

/// What a played item is on the server, for its watch progress.
public enum NativePlaybackKind: String, Equatable, Sendable {
    case movie = "Movie"
    case episode = "Episode"
}

#if os(iOS)
/// Confirmed position for one native channel launch. The identifier is
/// local and has no relation to a server ticket or a library file ID.
public struct NativeChannelPosition: Equatable, Sendable {
    public let id: UUID
    public let positionMS: UInt64
    public let durationMS: UInt64?
    public let ended: Bool

    public init(id: UUID, positionMS: UInt64, durationMS: UInt64?, ended: Bool) {
        self.id = id
        self.positionMS = positionMS
        self.durationMS = durationMS
        self.ended = ended
    }
}

/// One file to play (`NativeAuthorityOwner.play(_:)`): the media file the
/// ticket and stream name, the movie or episode its progress belongs to, and
/// the facts Rust picks its engine from.
public struct NativePlaybackRequest: Equatable, Sendable {
    /// The session it was made under. A request from another account, server
    /// or session is refused; a token refresh or a library scan keeps it.
    public var authority: Authority
    /// The media file: its ticket, its stream and the device checkpoint.
    public var file: UUID
    /// The movie or episode whose watch progress it reports.
    public var logical: UUID
    public var kind: NativePlaybackKind
    /// For the lock screen and the player's chrome.
    public var title: String
    /// Where it starts, from Rust's start decision (`LaunchDecision.startMs`).
    public var startMS: UInt64
    /// Load at the chosen position without starting either decoder's clock.
    public var startPaused: Bool = false
    /// Explicit details shortcut only. A party preroll alone never enables
    /// Story before the first real Play.
    public var storyStart: Bool = false
    /// Chosen in the open player: languages chosen by hand for the episode before go on.
    public var nextEpisode: Bool = false
    /// Another file of the title, which the viewer has just picked. The server remembers it for them.
    public var source: String? = nil
    /// Only the cut of this very file will do: others watch it as well, or the start is a place in it.
    public var together: Bool = false
    /// Channel playback reports through its own receipt chain. It must never
    /// create a parallel ordinary viewing or overwrite a local file bookmark.
    public var channelLaunchID: UUID? = nil
    /// Sync Play renders an ordinary file. Its first journal write is
    /// conditional on the same channel play still being authorized.
    public var channelOccurrence: UUID? = nil
    /// Rust's launch intent. Starting at zero alone does not mean replay.
    public var intent: ServerIntent
    /// What library sync knows of the file, for `choosePlaybackEngine`.
    public var facts: EngineFacts

    public init(authority: Authority, file: UUID, logical: UUID, kind: NativePlaybackKind, title: String,
                startMS: UInt64, facts: EngineFacts, intent: ServerIntent = .resume) {
        self.authority = authority
        self.file = file
        self.logical = logical
        self.kind = kind
        self.title = title
        self.startMS = startMS
        self.intent = intent
        self.facts = facts
    }
}

/// The owner's playback, for product screens (`NativeAuthorityOwner.playback`).
/// The owner publishes into it after every playback transition; reading it
/// grants nothing.
@MainActor
@Observable
public final class NativePlaybackState {
    public enum Phase: Equatable, Sendable {
        /// Nothing requested, or the player was closed.
        case idle
        /// A request is being admitted: its ticket, its stream and its start.
        case loading
        /// Loaded and asked to play, but no frames are advancing yet.
        case buffering
        case playing
        case paused
        /// The file played to its end and was released.
        case ended
        /// Released while the session stayed ready; `.parked` is offered again.
        case stopped(NativePlaybackStop)
    }
    public internal(set) var phase: Phase = .idle
    /// The latest request, kept until the player is closed or the session ends.
    public internal(set) var request: NativePlaybackRequest?
    /// The engine of the loaded item; nil while nothing is loaded.
    public internal(set) var engine: NativePlaybackEngine?
    /// The active engine's last observation (position, duration, rate).
    public internal(set) var observation: NativeMediaSession.Observation?
    /// Requested speed, including temporary watch-party trims. Pausing does
    /// not discard the chosen speed.
    public internal(set) var rate: Float = 1
    public internal(set) var localPictureInPictureAvailable = false
    /// A few words where the server converts what plays.
    public internal(set) var note: String?
    /// With `.refused`: the source that would play the title if the viewer agreed. The sentence says how it differs.
    public internal(set) var offer: FilmSource?
    /// The active item only. Empty when it is released or replaced.
    public internal(set) var sound: PlaybackSound?
    public internal(set) var readiness = PlaybackReadiness()
    /// Playback can be admitted now: native permits are bound to the verified
    /// grant and a route exists. False while the session connects, after it
    /// ends, and while an outage keeps it from verifying again.
    public internal(set) var substrateReady = false

    init() {}
}
#endif
