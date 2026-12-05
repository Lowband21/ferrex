/// A native track identity is meaningful only within one prepared media generation.
public struct NativePlaybackTrack: Sendable {
    public let id: String
    public let name: String
    public let selected: Bool
    public let language: String?
    public let channels: UInt32?
}
