import Foundation

/// Current facts only. No engine can say what a listener heard. In particular,
/// an enabled AVPlayerItemTrack isn't a decoded or rendered audio buffer.
public struct PlaybackSound: Equatable, Encodable, Sendable {
    public enum Session: String, Encodable, Sendable {
        case idle, activated, configurationFailed, activationFailed, interrupted, reset
    }
    public enum Tracks: String, Encodable, Sendable {
        case unknown, absent, present, playable, unsupported, inspectionFailed
    }
    public enum Selection: String, Encodable, Sendable {
        case unknown, unselected, selected, disabled, unsupported
    }
    public enum Recovery: String, Encodable, Sendable {
        case none, requested, confirmed, failed
    }
    public enum Counter: String, Encodable, Sendable {
        case unknown, zero, positive, advancing, unchanged, reset

        static func reading(_ value: UInt64?, after previous: UInt64?) -> Counter {
            guard let value else { return .unknown }
            guard let previous else { return value == 0 ? .zero : .positive }
            if value < previous { return .reset }
            if value > previous { return .advancing }
            return value == 0 ? .zero : .unchanged
        }
    }

    public internal(set) var session: Session = .idle
    public internal(set) var outputPresent: Bool?
    public internal(set) var outputVolumeZero: Bool?
    public internal(set) var muted: Bool?
    public internal(set) var playerVolumeZero: Bool?
    public internal(set) var tracks: Tracks = .unknown
    public internal(set) var selection: Selection = .unknown
    public internal(set) var itemTrackEnabled: Bool?
    public internal(set) var recovery: Recovery = .none
    public internal(set) var decoded: Counter = .unknown
    public internal(set) var playedBuffers: Counter = .unknown

    /// libVLC can return -1 when it has no audio output. The Boolean
    /// VLCKit mute getter cannot represent that sentinel. Don't report
    /// mute from an unavailable output, even if the wrapper returns true.
    mutating func sampleLocalLevel(volume: Int?, isMuted: @autoclosure () -> Bool?) {
        guard let volume, volume >= 0 else {
            playerVolumeZero = nil
            muted = nil
            return
        }
        playerVolumeZero = volume == 0
        muted = isMuted()
    }

    /// A replacement grant may install a new item on the same player.
    /// Keep current output and session observations, never the old tracks.
    mutating func resetTrackEvidence(inspectionFailed: Bool = false) {
        tracks = inspectionFailed ? .inspectionFailed : .unknown
        selection = .unknown
        itemTrackEnabled = nil
        recovery = .none
        decoded = .unknown
        playedBuffers = .unknown
    }
}
