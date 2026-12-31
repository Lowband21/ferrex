#if canImport(AVFoundation)
import AVFoundation
import Foundation

/// Controls use the time domain AVPlayer reports for this playlist. A
/// transport discontinuity can leave several distinct seekable ranges.
@MainActor
public enum BroadcastPlayback {
    static func player(at manifest: URL) -> AVPlayer {
        let asset = AVURLAsset(url: manifest, options: [AVURLAssetHTTPCookiesKey: [HTTPCookie]()])
        let item = AVPlayerItem(asset: asset)
        // Keep the playlist edge current while the viewer is paused.
        item.canUseNetworkResourcesForLiveStreamingWhilePaused = true
        let player = AVPlayer(playerItem: item)
        player.allowsExternalPlayback = false
        return player
    }

    private static func ranges(_ player: AVPlayer) -> [CMTimeRange] {
        let available = player.currentItem?.seekableTimeRanges ?? []
        return available.compactMap { value -> CMTimeRange? in
            let range = value.timeRangeValue
            guard range.isValid, range.start.isNumeric, range.end.isNumeric, range.duration.seconds > 0 else { return nil }
            return range
        }.sorted { CMTimeCompare($0.start, $1.start) < 0 }
    }

    public static func secondsBehindLive(_ player: AVPlayer) -> Int? {
        guard let last = ranges(player).last else { return nil }
        let offset = last.end.seconds - player.currentTime().seconds
        guard offset.isFinite else { return nil }
        return Int(min(86_400, max(0, offset)))
    }

    /// A growing playlist keeps its first segment. Read the playback
    /// clock relative to that origin, even when paused far behind the edge.
    public static func recordingPosition(_ player: AVPlayer) -> Int? {
        guard let first = ranges(player).first else { return nil }
        let elapsed = player.currentTime().seconds - first.start.seconds
        guard elapsed.isFinite, elapsed > 0, elapsed * 1000 < Double(Int.max) else { return nil }
        return Int(elapsed * 1000)
    }

    public static func beginning(_ player: AVPlayer) async -> Bool {
        guard let first = ranges(player).first else { return false }
        return await player.seek(to: first.start, toleranceBefore: .zero, toleranceAfter: .zero)
    }

    public static func jumpToLive(_ player: AVPlayer) {
        guard let last = ranges(player).last else { return }
        // Stay just inside the last playable part, even on an EVENT
        // playlist whose advertised default is the start of the recording.
        let edge = CMTimeSubtract(last.end, CMTime(seconds: 1.5, preferredTimescale: 600))
        player.seek(to: CMTimeMaximum(last.start, edge))
        player.play()
    }

    static func previousTime(in ranges: [CMTimeRange], at now: CMTime) -> CMTime? {
        guard now.isNumeric, let first = ranges.first else { return nil }
        let wanted = CMTimeSubtract(now, CMTime(seconds: 30, preferredTimescale: 600))
        guard let range = ranges.last(where: { CMTimeCompare($0.start, wanted) <= 0 }) else {
            return first.start
        }
        // If the target was lost in a gap, land in the last playable
        // second before the break, never on its exclusive upper bound.
        if CMTimeCompare(wanted, range.end) >= 0 {
            let previous = CMTimeSubtract(range.end, CMTime(seconds: 1, preferredTimescale: 600))
            return CMTimeMaximum(range.start, previous)
        }
        return wanted
    }

    public static func rewind(_ player: AVPlayer) {
        guard let target = previousTime(in: ranges(player), at: player.currentTime()) else { return }
        player.seek(to: target)
    }
}
#endif
