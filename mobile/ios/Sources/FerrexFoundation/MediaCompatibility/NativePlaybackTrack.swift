import Foundation

/// A native track identity is meaningful only within one prepared media generation.
public struct NativePlaybackTrack: Sendable {
    public let id: String
    /// What the file or the stream calls it, where the player tells.
    var title: String? = nil
    public var name: String
    public let selected: Bool
    public let language: String?
    public let channels: UInt32?

    /// A yet-to-be-selected external track has no native decoder id.
    public static func file(id: String, name: String, language: String?, selected: Bool) -> Self {
        Self(id: id, title: name, name: name, selected: selected, language: language, channels: nil)
    }
}

/// Even an action without a track ID (Subtitles Off) must name the exact
/// item that supplied the menu. AVPlayer can replace an item on renewal.
public struct NativePlaybackTracks: Sendable {
    public let generation: UUID
    public let audio: [NativePlaybackTrack]
    public let subtitles: [NativePlaybackTrack]
    public let canDisableSubtitles: Bool

    public enum Selection: Sendable {
        case audio(String)
        case subtitle(String?)
    }
}
