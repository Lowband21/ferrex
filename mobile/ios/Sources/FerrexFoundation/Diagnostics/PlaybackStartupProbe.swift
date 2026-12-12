import Foundation

/// Live player presentation, cleared with the item. No event list or export.
public struct PlaybackReadiness: Sendable, Equatable {
    public internal(set) var readyMS: UInt32?
    public internal(set) var playingMS: UInt32?
    public internal(set) var displayMS: UInt32?
}

/// State for one active admission, discarded on replacement. Carries only a
/// monotonic start across the primary-to-local fallback. No media identity or
/// position is sent to diagnostics, including on a seek failure.
@MainActor
final class PlaybackStartupProbe {
    typealias Phase = PlaybackDiagnostic.Phase
    typealias Outcome = PlaybackDiagnostic.Outcome

    private(set) var readiness = PlaybackReadiness()
    var onReadiness: (@MainActor (PlaybackReadiness) -> Void)?

    private let probes: PlaybackDiagnostics
    private(set) var origin: PlaybackDiagnostics.Span?
    private(set) var engine: NativePlaybackEngine?
    private var seen = Set<Phase>()
    private var buffering: PlaybackDiagnostics.Span?
    private var primarySeek: PlaybackDiagnostics.Span?
    private var seekSequence: UInt64 = 0
    private var localSeek: (span: PlaybackDiagnostics.Span, seconds: Double, deadline: ContinuousClock.Instant)?

    init(probes: PlaybackDiagnostics = .shared) { self.probes = probes }

    func start(_ tap: PlaybackDiagnostics.Span?) {
        stop()
        origin = tap ?? probes.playStart()
    }

    func chose(_ engine: NativePlaybackEngine) { self.engine = engine }

    /// Readiness, the first observed playing state and display evidence are
    /// independent. An audio-only item may never produce display evidence.
    func milestone(_ phase: Phase, outcome: Outcome = .completed) {
        guard let origin, !seen.contains(phase) else { return }
        seen.insert(phase)
        let elapsed = origin.mark(phase, engine: engine, outcome: outcome)
        guard outcome == .completed else { return }
        switch phase {
        case .playerReady: readiness.readyMS = elapsed
        case .playing: readiness.playingMS = elapsed
        case .displayReadyProxy, .displayedPicture: readiness.displayMS = elapsed
        default: return
        }
        onReadiness?(readiness)
    }

    /// The local player's displayed picture counter can advance during
    /// paused preroll. It says nothing about play intent or the starting seek.
    func observedLocalPictures(_ count: UInt64?) {
        guard engine == .local, let count, count > 0 else { return }
        milestone(.displayedPicture)
    }

    func waiting(_ waiting: Bool, playing: Bool) {
        guard let engine, origin != nil else { return }
        if waiting {
            if buffering == nil { buffering = probes.begin(.bufferingProxy, engine: engine) }
        } else {
            buffering?.finish(playing ? .completed : .cancelled)
            buffering = nil
        }
        if playing { milestone(.playing) }
    }

    /// A late completion may arrive after a seek was superseded or the
    /// whole player item was replaced. Terminate each observed wait once.
    func seekingPrimary() -> (@MainActor @Sendable (Bool) -> Void)? {
        primarySeek?.finish(.cancelled)
        primarySeek = nil
        guard engine == .primary, let span = probes.begin(.seek, engine: .primary) else { return nil }
        primarySeek = span
        seekSequence &+= 1
        let sequence = seekSequence
        return { [weak self] finished in
            guard let self, self.seekSequence == sequence, let active = self.primarySeek else { return }
            self.primarySeek = nil
            active.finish(finished ? .completed : .cancelled)
        }
    }

    func seekingLocal(to seconds: Double, initial: Bool = false, now: ContinuousClock.Instant = .now) {
        localSeek?.span.finish(.cancelled)
        localSeek = nil
        guard let span = probes.begin(initial ? .startSeekPositionProxy : .seekPositionProxy, engine: .local) else { return }
        localSeek = (span, seconds, now.advanced(by: .seconds(15)))
    }

    func observedLocal(seconds: Double, now: ContinuousClock.Instant = .now) {
        guard let localSeek else { return }
        if now >= localSeek.deadline { finishLocalSeek(.timedOut) }
        else if abs(localSeek.seconds - seconds) <= 1.5 { finishLocalSeek(.completed) }
    }

    func finishLocalSeek(_ outcome: Outcome) {
        localSeek?.span.finish(outcome)
        localSeek = nil
    }

    func stop(_ outcome: Outcome = .cancelled) {
        milestone(.admission, outcome: outcome)
        finishLocalSeek(outcome)
        primarySeek?.finish(outcome)
        primarySeek = nil
        buffering?.finish(outcome)
        buffering = nil
        if readiness != PlaybackReadiness() {
            readiness = PlaybackReadiness()
            onReadiness?(readiness)
        }
        origin = nil
        engine = nil
        seen.removeAll(keepingCapacity: true)
    }
}
