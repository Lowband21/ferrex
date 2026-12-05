// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import AVFoundation
import MediaPlayer
import UIKit

/// Engineering harness media-session adapter. It observes AVPlayer, never an
/// expected/server position. Background/PiP playback is deliberately unavailable
/// until the peer media foundation proves renewal and revocation while playing.
/// Foreground media, audio interruptions, output loss and Now Playing are wired.
@MainActor
public final class NativeMediaSession {
    public enum Command: Sendable { case play, pause, seek(seconds: Double) }
    public enum ObservationSource: Sendable { case avPlayer, localDecoder }
    public struct Observation: Sendable {
        public let positionUS: UInt64
        public let durationUS: UInt64?
        public let playing: Bool
        public let rate: Double
        public let observedAtContinuousUS: UInt64
    }
    /// Runs synchronously before any item clear, including native notifications.
    public var beforeRevoke: (@MainActor () -> Void)?
    private var revoking = false
    private var audioActivated = false
    private let player: AVPlayer
    private let command: @MainActor (Command) -> Void
    private let observation: @MainActor (Observation) -> Void
    private var observationSource: ObservationSource = .avPlayer
    private var deadline: UInt64?
    private var leaseID = UUID()
    private var generation = UUID()
    private var timer: Timer?
    private var timeObserver: Any?
    private let observers = NativeNotificationSubscriptions()
    private var commands: [(MPRemoteCommand, Any)] = []
    private var title = ""
    private let remoteGate = MediaCommandGate()

    public init(player: AVPlayer,
                command: @escaping @MainActor (Command) -> Void,
                observation: @escaping @MainActor (Observation) -> Void) {
        self.player = player; self.command = command; self.observation = observation
    }
    public func start() throws { try start(observeSystemEvents: true) }

    /// Controlled lifecycle tests still observe real AVPlayer time. Only the
    /// system-event source is replaced; production owner initialization enables it.
    func start(observeSystemEvents: Bool) throws {
        stop()
        if observeSystemEvents {
            try AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
            try AVAudioSession.sharedInstance().setActive(true)
            audioActivated = true
            observe(AVAudioSession.interruptionNotification, payloadKey: AVAudioSessionInterruptionTypeKey) { host, raw in
                if raw == AVAudioSession.InterruptionType.began.rawValue {
                    host.revoke()
                }
                // Interruption end never auto-plays; shared controller/user decides.
            }
            observe(AVAudioSession.routeChangeNotification) { host, _ in
                // Every output topology change requires fresh owner admission.
                // Never let a newly attached route inherit an old media capability.
                host.revoke()
            }
            observe(AVAudioSession.mediaServicesWereResetNotification) { host, _ in host.revoke() }
            observe(UIApplication.willResignActiveNotification) { host, _ in host.revoke() }
            let center = MPRemoteCommandCenter.shared()
            register(center.playCommand, command: .play)
            register(center.pauseCommand, command: .pause)
            registerSeek(center.changePlaybackPositionCommand)
        }
        let attempt = generation
        timeObserver = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 0.25, preferredTimescale: 600), queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.generation == attempt else { return }
                self.emitObservation()
            }
        }
    }
    private func observe(_ name: Notification.Name, payloadKey: String? = nil,
                         action: @escaping @MainActor (NativeMediaSession, UInt?) -> Void) {
        observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] notification in
            // Notification/userInfo is not Sendable. Extract only the primitive
            // payload on the callback executor before entering the main actor.
            let payload = payloadKey.flatMap { notification.userInfo?[$0] as? UInt }
            MainActor.assumeIsolated { if let self { action(self, payload) } }
        })
    }
    private func register(_ remote: MPRemoteCommand, command value: Command) {
        remote.isEnabled = false
        let gate = remoteGate
        let token = remote.addTarget { [weak self] _ in
            guard let permit = gate.permit() else { return .commandFailed }
            // System handlers need not run on main. Accept an intent, then
            // recheck its exact lifetime before invoking the shared command port.
            Task { @MainActor [weak self] in
                guard let self, gate.isCurrent(permit), self.hasAuthority else { return }
                self.command(value)
            }
            return .success
        }
        commands.append((remote, token))
    }
    private func registerSeek(_ remote: MPChangePlaybackPositionCommand) {
        remote.isEnabled = false
        let gate = remoteGate
        let token = remote.addTarget { [weak self] event in
            guard let seconds = (event as? MPChangePlaybackPositionCommandEvent)?.positionTime,
                  seconds.isFinite, seconds >= 0, let permit = gate.permit() else { return .commandFailed }
            // Extract the primitive on the callback executor; the native event
            // itself is never transferred to the main actor.
            Task { @MainActor [weak self] in
                guard let self, gate.isCurrent(permit), self.hasAuthority else { return }
                self.command(.seek(seconds: seconds))
            }
            return .success
        }
        commands.append((remote, token))
    }
    /// Media authority is the owner's verified lease alone. The app's state is
    /// not part of it: the owner decides what the app's lifecycle releases.
    private var hasAuthority: Bool {
        guard let deadline else { return false }
        return HostClock.sample().continuousUS < deadline
    }

    /// Only call with the current shared lease's conservative monotonic deadline.
    public func authorize(title: String, validUntilContinuousUS: UInt64, observationSource: ObservationSource = .avPlayer) {
        self.observationSource = observationSource
        self.title = title
        deadline = validUntilContinuousUS
        leaseID = UUID()
        let issuedLease = leaseID
        timer?.invalidate()
        let now = HostClock.sample().continuousUS
        guard validUntilContinuousUS > now else { revoke(); return }
        remoteGate.authorize(until: validUntilContinuousUS)
        for (command, _) in commands { command.isEnabled = true }
        timer = Timer.scheduledTimer(withTimeInterval: Double(validUntilContinuousUS - now) / 1_000_000,
                                    repeats: false) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.leaseID == issuedLease else { return }
                self.revoke()
            }
        }
        emitObservation()
    }
    public func revoke() {
        guard !revoking else { return }
        revoking = true
        defer { revoking = false }
        beforeRevoke?()
        clearPresentation()
    }
    /// Owner-only media replacement after all transports have been invalidated.
    /// Account authority may remain current while one chosen item replaces another.
    func clearPresentation() {
        deadline = nil
        leaseID = UUID()
        remoteGate.revoke()
        timer?.invalidate()
        timer = nil
        player.pause()
        // Pause alone leaves buffering and the old account's last frame alive.
        player.replaceCurrentItem(with: nil)
        for (command, _) in commands { command.isEnabled = false }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
    }
    private func emitObservation() {
        guard observationSource == .avPlayer, deadline != nil else { return }
        guard hasAuthority else { revoke(); return }
        let seconds = player.currentTime().seconds
        guard seconds.isFinite, seconds >= 0, seconds < Double(UInt64.max) / 1_000_000 else { return }
        let duration = player.currentItem?.duration.seconds ?? .nan
        let durationUS = duration.isFinite && duration > 0 && duration < Double(UInt64.max) / 1_000_000
            ? UInt64(duration * 1_000_000) : nil
        let playing = player.timeControlStatus == .playing && player.rate > 0
        publish(Observation(positionUS: UInt64(seconds * 1_000_000), durationUS: durationUS, playing: playing, rate: Double(player.rate),
                            observedAtContinuousUS: HostClock.sample().continuousUS))
    }
    /// Forward only facts from the currently selected decoder. The owner checks
    /// its media generation before calling; AVPlayer's idle clock is suppressed.
    func observeLocalDecoder(_ value: Observation) {
        guard observationSource == .localDecoder, deadline != nil else { return }
        guard hasAuthority else { revoke(); return }
        publish(value)
    }
    private func publish(_ value: Observation) {
        observation(value)
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: title,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: Double(value.positionUS) / 1_000_000,
            MPNowPlayingInfoPropertyPlaybackRate: value.playing ? value.rate : 0.0
        ]
        if let duration = value.durationUS { info[MPMediaItemPropertyPlaybackDuration] = Double(duration) / 1_000_000 }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info
    }
    public func stop() {
        generation = UUID()
        revoke()
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        timeObserver = nil
        observers.cancel()
        for (command, token) in commands { command.removeTarget(token) }
        commands.removeAll()
        if audioActivated {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
            audioActivated = false
        }
    }
}

/// Thread-safe admission for system command callbacks. Execution is still on
/// MainActor and fenced again, so a queued old command cannot cross revocation.
private final class MediaCommandGate: @unchecked Sendable {
    private let lock = NSLock()
    private var value: (id: UUID, until: UInt64)?
    func authorize(until: UInt64) {
        lock.lock(); defer { lock.unlock() }
        value = (UUID(), until)
    }
    func revoke() {
        lock.lock(); defer { lock.unlock() }
        value = nil
    }
    func permit() -> UUID? {
        lock.lock(); defer { lock.unlock() }
        guard let value, HostClock.sample().continuousUS < value.until else { return nil }
        return value.id
    }
    func isCurrent(_ id: UUID) -> Bool { permit() == id }
}
#endif
