import Foundation

/// Why the chosen item stopped while the session stayed ready
/// (`NativeAuthorityOwner.playbackStop`). None of these is a loss of session
/// authority: the session, its route and its caches are untouched, and playing
/// the item again resumes at its last checkpoint. An authority loss (sign-out,
/// another account or server, refused or lapsed access) ends the session
/// instead, and clears this.
public enum NativePlaybackStop: Equatable, Sendable {
    /// The item's media grant lapsed, or could not be renewed before its
    /// cutoff (no answer from the server for the whole renewal window).
    case grantLapsed
    /// The player could not continue the stream: unsupported, unreadable or lost.
    case streamFailed
}
