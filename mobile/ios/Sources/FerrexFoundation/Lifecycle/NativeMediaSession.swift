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
    public struct Observation: Sendable {
        public let positionUS: UInt64
        public let playing: Bool
        public let observedAtContinuousUS: UInt64
    }
    /// Runs synchronously before any item clear, including native notifications.
    public var beforeRevoke: (@MainActor () -> Void)?
    private var revoking = false
    private let player: AVPlayer
    private let command: @MainActor (Command) -> Void
    private let observation: @MainActor (Observation) -> Void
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
    public func start() throws {
        stop()
        try AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
        try AVAudioSession.sharedInstance().setActive(true)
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
        // Seek dispatch is intentionally left to the shared typed playback port;
        // enabling it without that consumer would advertise a false capability.
        center.changePlaybackPositionCommand.isEnabled = false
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
    private var hasAuthority: Bool {
        guard UIApplication.shared.applicationState == .active, let deadline else { return false }
        return HostClock.sample().continuousUS < deadline
    }

    /// Only call with the current shared lease's conservative monotonic deadline.
    public func authorize(title: String, validUntilContinuousUS: UInt64) {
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
        guard deadline != nil else { return }
        guard hasAuthority else { revoke(); return }
        let seconds = player.currentTime().seconds
        guard seconds.isFinite, seconds >= 0, seconds < Double(UInt64.max) / 1_000_000 else { return }
        let playing = player.timeControlStatus == .playing && player.rate > 0
        observation(Observation(positionUS: UInt64(seconds * 1_000_000), playing: playing,
                                observedAtContinuousUS: HostClock.sample().continuousUS))
        MPNowPlayingInfoCenter.default().nowPlayingInfo = [
            MPMediaItemPropertyTitle: title,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: seconds,
            MPNowPlayingInfoPropertyPlaybackRate: playing ? Double(player.rate) : 0
        ]
    }
    public func stop() {
        generation = UUID()
        revoke()
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        timeObserver = nil
        observers.cancel()
        for (command, token) in commands { command.removeTarget(token) }
        commands.removeAll()
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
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
