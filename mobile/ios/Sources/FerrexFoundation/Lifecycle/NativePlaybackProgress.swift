#if os(iOS)
import Foundation

/// One local viewing spans pause, park, credential rotation and fallback.
/// Only confirmed engine samples enter the journal. Playback never awaits
/// Begin or an observation and never uses a progress POST as a fallback.
@MainActor
final class NativePlaybackProgress {
    struct Sample: Equatable {
        let positionMS: Int64
        let durationMS: Int64?

        /// Check the decoder's last real clock before EOF normalization.
        /// The final frame may precede the end of the container slightly.
        var shortOfChannelEnd: Bool {
            guard let durationMS else { return false }
            return durationMS - positionMS > 2_000
        }

        init?(positionUS: UInt64, durationUS: UInt64?, terminal: ViewingTerminal) {
            let duration = durationUS.map { Int64($0 / 1_000) }.flatMap { $0 > 0 ? $0 : nil }
            let position = Int64(positionUS / 1_000)
            // A seek/replacement clock can transiently read zero. The server
            // treats this as clear. An actual EOF is completion even when the
            // decoder has reset its clock or never learned the duration.
            if terminal == .eof {
                positionMS = duration ?? position
            } else {
                guard let duration, position > 0 else { return nil }
                positionMS = min(position, duration)
            }
            durationMS = duration
        }
    }

    private struct Viewing {
        let binding: WriteBinding
        let media: NativeWatchMedia
        let replay: Bool
        let channelOccurrence: UUID?
        let begin = UUID()
        let generation = Int64.random(in: 1...Int64.max)
        var sequence: Int64 = 0
        var previous: UUID?
        var last: Sample?
    }

    private var viewing: Viewing?
    private var startedPlaying = false
    private let persist: (JournalOperation, WriteBinding) throws -> Void

    init(persist: @escaping (JournalOperation, WriteBinding) throws -> Void) {
        self.persist = persist
    }

    var needsChannelStart: Bool { viewing?.channelOccurrence != nil && viewing?.sequence == 0 }

    func start(_ media: NativeWatchMedia, binding: WriteBinding?, replay: Bool, continuing: Bool,
               channelOccurrence: UUID? = nil) {
        startedPlaying = false
        guard let binding else { viewing = nil; return }
        if continuing, viewing?.binding == binding, viewing?.media == media, viewing?.channelOccurrence == channelOccurrence { return }
        viewing = Viewing(binding: binding, media: media, replay: replay, channelOccurrence: channelOccurrence)
    }

    /// A successful resume seek can expose a completion-sized position
    /// before the player has run. Require the active engine to report
    /// playback before accepting that clock, even after a parked reload.
    func observedPlaying() { startedPlaying = true }

    /// Commit a small event synchronously before the caller releases the
    /// engine. Only a successful commit may become a successor's predecessor.
    @discardableResult
    func report(_ sample: Sample?, terminal: ViewingTerminal) throws -> Bool {
        guard var current = viewing else { return false }
        defer { if terminal != .heartbeat { viewing = nil } }
        let confirmed = startedPlaying || terminal == .eof ? sample : nil
        guard let sample = confirmed ?? (terminal == .stop ? current.last : nil) else { return false }
        let event = ViewingEvent(media: current.media, beginID: current.begin, replayFromBeginning: current.replay,
                                 generation: current.generation, sequence: current.sequence + 1,
                                 positionMS: sample.positionMS, durationMS: sample.durationMS, terminal: terminal,
                                 channelOccurrence: current.channelOccurrence)
        let operation = try event.operation(id: UUID(), previous: current.previous)
        try persist(operation, current.binding)
        current.previous = operation.id
        current.sequence = event.sequence
        current.last = sample
        viewing = current
        return true
    }

    /// Retiring a grant cannot discard any operation already committed.
    func reset() { viewing = nil }
}
#endif
