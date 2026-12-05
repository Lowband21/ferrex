import Foundation

/// Why the chosen item stopped while the session stayed ready
/// (`NativeAuthorityOwner.playbackStop`). None of these is a loss of session
/// authority: the session, its route and its caches are untouched, and playing
/// the item again resumes at its last checkpoint. An authority loss (sign-out,
/// another account or server) ends the session instead, and clears this.
public enum NativePlaybackStop: Equatable, Sendable {
    /// Released while it could not continue, and still offered: its media grant
    /// lapsed (for example while the app was suspended), the route was dialed
    /// again after a suspension, or the system reset its media services. It
    /// stays on the lock screen, paused, and Play (in the app with `resume()`,
    /// or on the lock screen) loads it again at its checkpoint. In the
    /// background the paused grace still applies.
    case parked
    /// The item's media grant lapsed and it could not be offered again.
    case grantLapsed
    /// The player could not continue the stream: unsupported, unreadable or lost.
    case streamFailed
    /// Paused in the background for longer than the paused grace (ten minutes,
    /// as Android's playback service): released for good.
    case pausedTooLong
    /// A system proxy is configured while the direct route is in use: media to
    /// its loopback address cannot be kept away from the proxy, so it stopped.
    /// Play again once the proxy is off; `play` refuses with
    /// `PlaybackTransportError.proxyIsolationUnavailable` until then.
    case proxyIsolation
}
