#if os(iOS)
import Foundation

/// The body of `POST api/v1/watch/progress`, the legacy route Android's
/// remote-admitted playback writes (`OkHttpPlaybackProgressReporter`). The
/// server upserts the account's progress row for `media_id`, the same row
/// Android's ordinary viewings write and `GET api/v1/media/{id}/progress`
/// reads; at 95 % it records the item as watched.
///
/// Encoded here rather than in client-core for now (a recorded divergence,
/// `mobile/ios/README.md`).
struct WatchProgressWire: Encodable, Equatable, Sendable {
    /// The movie or episode (the logical item), lowercased.
    let media_id: String
    /// `Movie` or `Episode`.
    let media_type: String
    /// Seconds, within `[0, duration]`.
    let position: Double
    /// Seconds.
    let duration: Double
    /// The media file that played, lowercased.
    let last_media_uuid: String

    /// The sample for `request` at `positionUS`, or nil when it must not be
    /// sent: without a known duration, or at a position of zero or less, which
    /// the server takes as "clear" and answers by deleting the progress row.
    init?(request: NativePlaybackRequest, positionUS: UInt64, durationUS: UInt64?) {
        guard let durationUS, durationUS > 0 else { return nil }
        let duration = Double(durationUS) / 1_000_000
        let position = min(Double(positionUS) / 1_000_000, duration)
        guard position > 0 else { return nil }
        media_id = request.logical.uuidString.lowercased()
        media_type = request.kind.rawValue
        self.position = position
        self.duration = duration
        last_media_uuid = request.file.uuidString.lowercased()
    }
}

/// Server progress for the owner's playback: writes are sent one at a time,
/// in the order they were taken, and while one is in flight only the latest
/// waiting sample is kept. A progress sample is a last-writer-wins position
/// with no operation identity, so a dropped or repeated one only costs
/// staleness (no journal; a durable final flush is a later slice).
@MainActor
final class NativePlaybackProgress {
    struct Sample: Equatable, Sendable {
        let body: WatchProgressWire
        /// The session the sample was taken under; it is never sent under another.
        let generation: NativeSessionGeneration?
    }
    static let path = "api/v1/watch/progress"
    private let send: @MainActor (Sample) async -> Void
    private var waiting: Sample?
    private var inFlight: Task<Void, Never>?
    private var epoch = UUID()

    init(send: @escaping @MainActor (Sample) async -> Void) {
        self.send = send
    }

    /// Sends `sample` after every earlier one; replaces a sample still waiting.
    func report(_ sample: Sample) {
        waiting = sample
        if inFlight == nil { next() }
    }

    /// Drops the waiting sample. A write already in flight belongs to its own
    /// session and is fenced there.
    func reset() {
        epoch = UUID()
        waiting = nil
        inFlight = nil
    }

    /// Returns once every sample reported so far was sent or dropped.
    func written() async {
        while let task = inFlight { await task.value }
    }

    private func next() {
        guard let sample = waiting else {
            inFlight = nil
            return
        }
        waiting = nil
        let epoch = self.epoch
        inFlight = Task { @MainActor [weak self] in
            await self?.send(sample)
            guard let self, self.epoch == epoch else { return }
            self.next()
        }
    }
}
#endif
