// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import AVFoundation
import MediaPlayer
import UIKit

@MainActor
final class SystemAudioSession: NativeAudioSessionPort {
    func activatePlayback() throws {
        let session = AVAudioSession.sharedInstance()
        do { try session.setCategory(.playback, mode: .moviePlayback) }
        catch { throw AudioSessionFailure.configuration }
        do { try session.setActive(true) }
        catch { throw AudioSessionFailure.activation }
    }
    var output: AudioOutput {
        let session = AVAudioSession.sharedInstance()
        return AudioOutput(present: !session.currentRoute.outputs.isEmpty, volumeZero: session.outputVolume == 0)
    }
    func deactivate() {
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }
}

/// Media-session adapter for the shared owner. It observes AVPlayer (or the
/// local decoder's forwarded facts), never an expected/server position, and
/// follows iOS conventions with the Android phone's behaviour:
/// - The `.playback` audio session is activated when playback starts
///   (`activateForPlayback()`), never at launch, which would stop the user's
///   music while they browse; it is released when the item is cleared.
/// - An interruption (a call, Siri, an alarm, another app's audio) or the loss
///   of the output (headphones unplugged, AirPods out) pauses; playback resumes
///   when the system says it should. A new route, an interruption, resign-active
///   and the background never revoke anything.
/// - Lock-screen and remote commands (play, pause, toggle, skip back 15 s and
///   forward 30 s as Android's notification, scrub) work in any app state
///   while the owner's verified lease is current.
/// Artwork, next/previous and track commands belong to the player UI slice.
@MainActor
public final class NativeMediaSession {
    public enum Command: Equatable, Sendable { case play, pause, seek(seconds: Double) }
    public enum ObservationSource: Sendable { case avPlayer, localDecoder }
    public struct Observation: Sendable, Equatable {
        public let positionUS: UInt64
        public let durationUS: UInt64?
        public let playing: Bool
        public let rate: Double
        public let observedAtContinuousUS: UInt64
        public internal(set) var timingUncertaintyUS: UInt64 = 0
    }
    /// A lock-screen or remote command, reduced to primitives on the system's
    /// callback executor.
    enum RemoteCommand: Equatable, Sendable {
        case play, pause, toggle
        case track(previous: Bool)
        /// Relative to the last observed position.
        case skip(seconds: Double)
        case seek(seconds: Double)
    }
    /// Lock-screen skip intervals, as Android's playback notification.
    static let skipBackwardSeconds: Double = 15
    static let skipForwardSeconds: Double = 30
    /// Runs synchronously before the item is cleared because the owner's lease
    /// lapsed here (its deadline passed without a renewal).
    public var beforeRevoke: (@MainActor () -> Void)?
    /// The system reset its media services: every player item and the audio
    /// session's configuration are gone. The owner releases the item; the
    /// session's authority is untouched.
    var onMediaServicesReset: (@MainActor () -> Void)?
    private var revoking = false
    private let audio: PlaybackAudioSession
    var onAudioChange: (@MainActor (PlaybackDiagnostic.Phase) -> Void)?
    /// A coordinated viewing can consume user input. System safety pauses
    /// remain unconditional, even for a guest with host-only controls.
    var routeUserCommand: (@MainActor (Command) -> Bool)?
    var onSafetyPause: (@MainActor () -> Void)?
    func sampleAudio(into sound: inout PlaybackSound) { audio.sample(into: &sound) }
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
    private(set) var listeningTitle: String?
    private var listeningArtist: String?
    private var listeningArt: MPMediaItemArtwork?

    /// Only an already authorized Music session can expose cover art. A
    /// transition clears it synchronously before the next fetch begins.
    public func setListeningArt(_ image: UIImage?) {
        guard hasAuthority, listeningTitle != nil, audioOnly else { return }
        listeningArt = image.map { cover in
            MPMediaItemArtwork(boundsSize: cover.size) { _ in cover }
        }
        nowPlayingAnchor = nil
        emitObservation()
    }
    private var changeTrack: (@MainActor (Bool) -> Void)?

    /// Set before starting a non-private listening session. Playback still
    /// goes through the owner's lease and the existing system command gate.
    public func configureListening(title: String, artist: String?, changeTrack: (@MainActor (Bool) -> Void)?) {
        guard commands.isEmpty, deadline == nil else { return }
        listeningTitle = title
        listeningArtist = artist
        self.changeTrack = changeTrack
    }
    public func transitionListening(title: String, artist: String?) {
        guard hasAuthority, listeningTitle != nil, audioOnly else { return }
        self.title = title
        listeningTitle = title
        listeningArtist = artist
        listeningArt = nil
        nowPlayingAnchor = nil
        lastPositionUS = nil
        lastDurationUS = nil
    }

    var audioOnly = false
    private let remoteGate = MediaCommandGate()
    /// The last published facts: what a toggle or a skip acts on, and whether
    /// an interruption stopped media that was playing.
    private var lastPlaying = false
    private var lastPositionUS: UInt64?
    private var lastDurationUS: UInt64?
    private var nowPlayingAnchor: (time: UInt64, position: UInt64, duration: UInt64?, rate: Double)?
    private var resumeAfterInterruption = false
    /// The engine can report its old rate after a pause, interruption or
    /// activation failure. Keep the controls paused until playback is allowed.
    private var pauseInEffect = false
    /// The owner released the item but still offers it, paused, until it
    /// resumes or clears it. Play is the only command that means anything.
    private(set) var parked = false

    public convenience init(player: AVPlayer,
                            command: @escaping @MainActor (Command) -> Void,
                            observation: @escaping @MainActor (Observation) -> Void) {
        self.init(player: player, audio: SystemAudioSession(), command: command, observation: observation)
    }
    init(player: AVPlayer, audio: any NativeAudioSessionPort,
         command: @escaping @MainActor (Command) -> Void,
         observation: @escaping @MainActor (Observation) -> Void) {
        self.player = player; self.audio = PlaybackAudioSession(audio); self.command = command; self.observation = observation
    }
    public func start() throws { try start(observeSystemEvents: true) }

    /// Controlled lifecycle tests still observe real AVPlayer time. Only the
    /// system-event source is replaced; production owner initialization enables
    /// it. Starting never touches the audio session.
    func start(observeSystemEvents: Bool) throws {
        stop()
        if observeSystemEvents {
            observe(AVAudioSession.interruptionNotification,
                    keys: [AVAudioSessionInterruptionTypeKey, AVAudioSessionInterruptionOptionKey]) { host, payload in
                guard let raw = payload[AVAudioSessionInterruptionTypeKey],
                      let type = AVAudioSession.InterruptionType(rawValue: raw) else { return }
                let options = AVAudioSession.InterruptionOptions(rawValue: payload[AVAudioSessionInterruptionOptionKey] ?? 0)
                host.interruption(began: type == .began, shouldResume: options.contains(.shouldResume))
            }
            observe(AVAudioSession.routeChangeNotification, keys: [AVAudioSessionRouteChangeReasonKey]) { host, payload in
                guard let raw = payload[AVAudioSessionRouteChangeReasonKey],
                      let reason = AVAudioSession.RouteChangeReason(rawValue: raw) else { return }
                host.routeChanged(reason)
            }
            observe(AVAudioSession.mediaServicesWereResetNotification) { host, _ in host.mediaServicesReset() }
            registerRemoteCommands()
        }
        let attempt = generation
        timeObserver = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 0.25, preferredTimescale: 600), queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.generation == attempt else { return }
                self.emitObservation()
            }
        }
    }
    private func observe(_ name: Notification.Name, keys: [String] = [],
                         action: @escaping @MainActor (NativeMediaSession, [String: UInt]) -> Void) {
        observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] notification in
            // Notification/userInfo is not Sendable. Extract only primitive
            // payload values on the callback executor before entering the main actor.
            var payload: [String: UInt] = [:]
            for key in keys {
                if let value = notification.userInfo?[key] as? UInt { payload[key] = value }
            }
            MainActor.assumeIsolated { if let self { action(self, payload) } }
        })
    }
    func registerRemoteCommands() {
        guard commands.isEmpty else { return }
        let center = MPRemoteCommandCenter.shared()
        register(center.playCommand) { _ in RemoteCommand.play }
        register(center.pauseCommand) { _ in RemoteCommand.pause }
        register(center.togglePlayPauseCommand) { _ in RemoteCommand.toggle }
        if changeTrack != nil {
            register(center.nextTrackCommand) { _ in .track(previous: false) }
            register(center.previousTrackCommand) { _ in .track(previous: true) }
        }
        center.skipBackwardCommand.preferredIntervals = [NSNumber(value: Self.skipBackwardSeconds)]
        register(center.skipBackwardCommand) { event in
            guard let skip = event as? MPSkipIntervalCommandEvent else { return nil }
            return RemoteCommand.skip(seconds: -skip.interval)
        }
        center.skipForwardCommand.preferredIntervals = [NSNumber(value: Self.skipForwardSeconds)]
        register(center.skipForwardCommand) { event in
            guard let skip = event as? MPSkipIntervalCommandEvent else { return nil }
            return RemoteCommand.skip(seconds: skip.interval)
        }
        register(center.changePlaybackPositionCommand) { event in
            guard let seconds = (event as? MPChangePlaybackPositionCommandEvent)?.positionTime,
                  seconds.isFinite, seconds >= 0 else { return nil }
            return RemoteCommand.seek(seconds: seconds)
        }
    }

    func removeRemoteCommands() {
        for (command, token) in commands { command.removeTarget(token) }
        commands.removeAll()
    }

    private func register(_ remote: MPRemoteCommand,
                          _ resolve: @escaping @Sendable (MPRemoteCommandEvent) -> RemoteCommand?) {
        remote.isEnabled = false
        let gate = remoteGate
        let token = remote.addTarget { [weak self] event in
            // System handlers need not run on main. Extract only primitives from
            // the event here, accept an intent, then recheck its exact lifetime
            // on the main actor before invoking the shared command port.
            guard let value = resolve(event), let permit = gate.permit() else { return .commandFailed }
            Task { @MainActor [weak self] in
                guard let self, gate.isCurrent(permit) else { return }
                self.perform(value)
            }
            return .success
        }
        commands.append((remote, token))
    }

    /// A remote command accepted under the current lease.
    func perform(_ remote: RemoteCommand) {
        guard hasAuthority else { return }
        let action: Command
        switch remote {
        case .track(let previous):
            if !parked { changeTrack?(previous) }
            return
        case .play: action = .play
        case .pause: action = .pause
        case .toggle:
            action = lastPlaying && !parked && !pauseInEffect ? .pause : .play
        case .skip(let seconds):
            guard !parked, let position = lastPositionUS else { return }
            var target = max(0, Double(position) / 1_000_000 + seconds)
            if let duration = lastDurationUS { target = min(target, Double(duration) / 1_000_000) }
            action = .seek(seconds: target)
        case .seek(let seconds): action = .seek(seconds: seconds)
        }
        if routeUserCommand?(action) == true { return }
        switch action {
        case .play: userRequestedPlayback()
        case .pause: cancelAutomaticResume()
        case .seek: break
        }
        if !parked || action == .play { command(action) }
    }

    /// The system interrupted the audio session (a call, Siri, an alarm,
    /// another app's audio), or ended that interruption.
    func interruption(began: Bool, shouldResume: Bool) {
        if began { onExcerptInterruption?() }
        if began, deadline == nil, audio.state != .activated { return }
        audio.interruption(began: began)
        if deadline != nil, !parked { onAudioChange?(.interruption) }
        if began {
            // The system has deactivated the session and paused the audio. The
            // owner pauses too (and checkpoints); remember whether it played.
            resumeAfterInterruption = deadline != nil && !parked && !pauseInEffect
                && (lastPlaying || player.rate > 0)
            holdPause()
            onSafetyPause?()
            if deadline != nil, !parked { command(.pause) }
        } else {
            let resume = resumeAfterInterruption && shouldResume && hasAuthority && !parked
            resumeAfterInterruption = false
            if resume { command(.play) }
        }
    }

    private func holdPause() {
        guard !pauseInEffect else { return }
        pauseInEffect = true
        guard hasAuthority, !parked, let lastPositionUS else { return }
        publishNowPlaying(positionUS: lastPositionUS, durationUS: lastDurationUS, rate: 0)
    }

    func cancelAutomaticResume() {
        resumeAfterInterruption = false
        holdPause()
    }

    func userRequestedPlayback() {
        resumeAfterInterruption = false
        pauseInEffect = false
        audio.userRequestedPlayback()
    }

    /// Output loss pauses rather than continuing aloud on the speaker. Any
    /// other route change keeps playing on the new route.
    func routeChanged(_ reason: AVAudioSession.RouteChangeReason) {
        // An engine switch can be waiting for a ticket with no loaded item.
        // Remember an output loss there too, without commanding a retired item.
        if reason == .oldDeviceUnavailable { onExcerptInterruption?(); cancelAutomaticResume(); onSafetyPause?() }
        guard deadline != nil, !parked else { return }
        onAudioChange?(.outputChange)
        if reason == .oldDeviceUnavailable { command(.pause) }
    }

    /// Every player item and the audio session's configuration are gone. The
    /// owner releases the item (not the session); the next playback configures
    /// and activates the audio session again.
    func mediaServicesReset() {
        onExcerptInterruption?()
        audio.reset()
        if deadline != nil, !parked { onAudioChange?(.mediaReset) }
        resumeAfterInterruption = false
        onMediaServicesReset?()
    }

    /// Both engines must honor a refusal. Keep the current item paused so
    /// an explicit Play can retry within the same verified lease.
    @discardableResult
    func activateForPlayback(startingItem: Bool = false) -> Bool {
        guard hasAuthority, !parked else { return false }
        defer { onAudioChange?(.sound) }
        // A new decoder can finish loading after Pause, output loss or a
        // refused activation. Admission alone cannot undo any of them.
        guard !startingItem || !pauseInEffect else { return false }
        let activated = audio.activate(engine: observationSource == .avPlayer ? .primary : .local)
        if activated {
            pauseInEffect = false
        } else {
            holdPause()
            // A remote timeline must not keep retrying a refused audio session.
            onSafetyPause?()
        }
        return activated
    }
    private func releaseAudio() { audio.release() }

    /// An excerpt of a film that is over needs the sound as well, beside a paused item or without one. It is no
    /// playback: the lock screen and an automatic resume know nothing of it.
    func activateForExcerpt(engine: NativePlaybackEngine) -> Bool {
        audio.userRequestedPlayback()
        return audio.activate(engine: engine)
    }
    /// The item beside it, if there is one, keeps the sound.
    func excerptEnded() { if deadline == nil { releaseAudio() } }
    /// The system takes the sound or the output away, which ends an excerpt.
    var onExcerptInterruption: (@MainActor () -> Void)?

    /// Media authority is the owner's verified lease alone. The app's state is
    /// not part of it: the owner decides what the app's lifecycle releases.
    private var hasAuthority: Bool {
        guard let deadline else { return false }
        return HostClock.sample().continuousUS < deadline
    }

    /// Only call with the current shared lease's conservative monotonic deadline.
    public func authorize(title: String, validUntilContinuousUS: UInt64, observationSource: ObservationSource = .avPlayer) {
        if title != self.title { nowPlayingAnchor = nil }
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

    /// The owner released the item with the session intact and still offers
    /// it: keep it on the lock screen, paused at `positionUS`, with commands
    /// enabled while the lease is current, so Play can bring it back.
    func park(positionUS: UInt64?, durationUS: UInt64?) {
        parked = true
        resumeAfterInterruption = false
        player.pause()
        player.replaceCurrentItem(with: nil)
        lastPlaying = false
        lastPositionUS = positionUS
        lastDurationUS = durationUS
        publishNowPlaying(positionUS: positionUS ?? 0, durationUS: durationUS, rate: 0)
    }

    public func revoke() {
        guard !revoking else { return }
        revoking = true
        defer { revoking = false }
        beforeRevoke?()
        clearPresentation()
    }
    enum Replacement { case automatic, userRequested }

    /// Replacements keep the audio session so other apps' audio does not
    /// resume between items. Only a fresh Play can retry after an interruption
    /// without an end notification. A fallback or redial has no such intent.
    func clearPresentation(for replacement: Replacement? = nil) {
        listeningArt = nil
        deadline = nil
        leaseID = UUID()
        parked = false
        resumeAfterInterruption = false
        if replacement != .automatic { pauseInEffect = false }
        lastPlaying = false
        lastPositionUS = nil
        lastDurationUS = nil
        nowPlayingAnchor = nil
        remoteGate.revoke()
        timer?.invalidate()
        timer = nil
        player.pause()
        // Pause alone leaves buffering and the old account's last frame alive.
        player.replaceCurrentItem(with: nil)
        for (command, _) in commands { command.isEnabled = false }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        switch replacement {
        case .userRequested?: audio.userRequestedPlayback()
        case .automatic?: break
        case nil: releaseAudio()
        }
    }
    private func emitObservation() {
        guard observationSource == .avPlayer, deadline != nil, !parked else { return }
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
    public func observeCatalogVideo(_ value: LocalPlaybackEngine.Observation) {
        observeLocalDecoder(Observation(positionUS: value.positionUS, durationUS: value.durationUS,
                                        playing: value.playing, rate: value.playing ? 1 : 0,
                                        observedAtContinuousUS: HostClock.sample().continuousUS))
    }

    func observeLocalDecoder(_ value: Observation) {
        guard observationSource == .localDecoder, deadline != nil, !parked else { return }
        guard hasAuthority else { revoke(); return }
        publish(value)
    }
    private func publish(_ value: Observation) {
        lastPlaying = value.playing
        lastPositionUS = value.positionUS
        lastDurationUS = value.durationUS
        let lease = leaseID
        observation(value)
        // The owner may revoke, park or replace the item while it consumes the
        // observation; never put the retired item back on the lock screen.
        guard leaseID == lease, deadline != nil, !parked else { return }
        let rate = value.playing && !pauseInEffect ? value.rate : 0
        // iOS advances elapsed time at the published rate. Keep every real
        // observation for progress and skip commands, but only reset the
        // system clock on a change or when it drifts from the decoder.
        if let anchor = nowPlayingAnchor, anchor.rate == rate, anchor.duration == value.durationUS,
           value.observedAtContinuousUS >= anchor.time {
            let elapsed = value.observedAtContinuousUS - anchor.time
            let expected = Double(anchor.position) + Double(elapsed) * rate
            if abs(expected - Double(value.positionUS)) < (rate == 0 ? 1 : 250_000) { return }
        }
        publishNowPlaying(positionUS: value.positionUS, durationUS: value.durationUS, rate: rate)
    }
    private func publishNowPlaying(positionUS: UInt64, durationUS: UInt64?, rate: Double) {
        nowPlayingAnchor = (HostClock.sample().continuousUS, positionUS, durationUS, rate)
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: title,
            MPNowPlayingInfoPropertyMediaType: audioOnly ? MPNowPlayingInfoMediaType.audio.rawValue : MPNowPlayingInfoMediaType.video.rawValue,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: Double(positionUS) / 1_000_000,
            MPNowPlayingInfoPropertyPlaybackRate: rate,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0
        ]
        if let artist = listeningArtist, !artist.isEmpty { info[MPMediaItemPropertyArtist] = artist }
        if let listeningArt { info[MPMediaItemPropertyArtwork] = listeningArt }
        if let duration = durationUS { info[MPMediaItemPropertyPlaybackDuration] = Double(duration) / 1_000_000 }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info
    }
    public func stop() {
        generation = UUID()
        revoke()
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        timeObserver = nil
        observers.cancel()
        changeTrack = nil
        listeningTitle = nil
        listeningArtist = nil
        removeRemoteCommands()
        releaseAudio()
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
