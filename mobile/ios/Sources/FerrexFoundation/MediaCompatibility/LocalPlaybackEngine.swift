#if os(iOS)
import AVKit
import Foundation
import UIKit
import VLCKit
import FerrexPresentationCore
import FerrexPresentationFfi

/// Native decoder for source containers AVPlayer cannot preserve. The shared
/// playback owner still decides play/pause/selection/episode order and authority.
/// No playlist auto-advance, remote renderer or independent account state exists.
@MainActor
public final class LocalPlaybackEngine {
    public typealias Container = LocalMediaContainer
    public typealias Track = NativePlaybackTrack
    public struct Observation: Sendable {
        public let positionUS: UInt64
        public let durationUS: UInt64?
        public let playing: Bool
        public let decodedVideo: UInt64
        public let hasStatistics: Bool
        public let decodedAudio: UInt64
        public let playedAudioBuffers: UInt64
        public let readBytes: UInt64
        public let displayedPictures: UInt64
        public let lostPictures: UInt64
        public let ended: Bool
    }
    public let view = UIView()
    private var drawable: LocalPlayerDrawable?
    private var displayed: DisplayedPicture?
    /// What the screen shows now, from the second time on that somebody asks: before that nobody remembers it.
    var displayedPixels: CVPixelBuffer? {
        guard authorized, let layer = DisplayedPicture.layer(in: view.layer) else { return nil }
        if displayed?.layer !== layer {
            displayed?.forget()
            displayed = DisplayedPicture(of: layer)
        }
        return displayed?.current
    }
    var onPictureCommand: (@MainActor (NativeMediaSession.RemoteCommand) -> Void)?
    var pictureInPictureAvailable: Bool { authorized && drawable?.available == true }
    func startPictureInPicture() { if authorized { drawable?.start() } }
    func stopPictureInPicture() { drawable?.stop() }
    public var onObservation: (@MainActor (Observation) -> Void)?
    public var onFailure: (@MainActor (LocalMediaError) -> Void)?
    // Transport-only terminal hook: retire ticket timers after natural EOF.
    // The public observation remains the shared owner's episode signal.
    var onEnd: (@MainActor () -> Void)?
    private var player: VLCMediaPlayer?
    private var stream: SeekableMediaInputStream?
    private var retiring: VLCMediaPlayer?
    private var timer: Timer?
    private let notifications = NativeNotificationSubscriptions()
    public private(set) var synchronizationObservation: NativeMediaSession.Observation?
    private var priorPoll: (time: UInt64, position: UInt64)?
    private(set) var rate: Float = 1
    private var normalVolume: Int32?
    private var gain: Float = 1
    private(set) var generation = UUID()
    var videoSize: CGSize { player?.videoSize ?? .zero }
    private var deadline: ContinuousClock.Instant?
    private var authorization: (@Sendable () -> Bool)?
    private let clock = ContinuousClock()
    private var didPlay = false
    private var interval: Range<UInt64>?
    /// The clock of a clip has been inside it. Until then VLCKit may give any time at all.
    private var clipBegan = false
    var isPaused: Bool { player?.state == .paused }
    private var recovery = AudioSelectionRecovery()
    private var priorAudio: AudioCounterSample?
    private var explicitAudioChoice = false
    /// Subtitle files that the decoder reads, deleted with it.
    private var subtitleFiles: [URL] = []
    /// The subtitles chosen last, which a file that VLC takes in later must not change.
    private var subtitleChoice: (turn: Int, id: String?) = (0, nil)

    public init() { view.backgroundColor = .black }

    /// Preparation never grants playback authority beyond the supplied lease.
    /// Await the old decoder stopping before allocating the next decoder; rapid
    /// episode changes cannot accumulate input workers or VideoToolbox sessions.
    public func prepare(source: any MediaByteSource, container: Container,
                        validFor lifetime: Duration, clip: Range<UInt64>? = nil,
                        authorization: @escaping @Sendable () -> Bool) async throws {
        let authorityDeadline = clock.now.advanced(by: lifetime)
        invalidate()
        let attempt = generation
        let stopDeadline = clock.now.advanced(by: .seconds(5))
        while let old = retiring, old.state != .stopped && old.state != .nothingSpecial && old.state != .error {
            guard clock.now < stopDeadline else { source.invalidate(); throw LocalMediaError.timedOut }
            do { try await Task.sleep(for: .milliseconds(20)) }
            catch { source.invalidate(); throw error }
            guard generation == attempt else { source.invalidate(); throw LocalMediaError.revoked }
        }
        retiring = nil
        guard authorization(), clock.now < authorityDeadline, generation == attempt else { source.invalidate(); throw LocalMediaError.revoked }
        let input = SeekableMediaInputStream(source: source)
        guard let media = VLCMedia(stream: input) else { source.invalidate(); throw LocalMediaError.invalidResponse }
        // Pin the demuxer to a negotiated source container. Do not let arbitrary
        // byte streams become network playlists with their own resource URLs.
        media.addOption(":demux=\(container.rawValue)")
        if let clip {
            guard !clip.isEmpty && clip.upperBound < UInt64(Int64.max) / 1_000 else {
                source.invalidate()
                throw LocalMediaError.invalidRange
            }
            media.addOption(":start-time=\(Double(clip.lowerBound) / 1_000)")
            media.addOption(":stop-time=\(Double(clip.upperBound) / 1_000)")
            interval = clip
            clipBegan = false
        }
        media.addOption(":start-paused")
        // Require the modern CoreMedia output. Its native pixel-buffer color/HDR
        // metadata path must not silently fall back to the legacy OpenGL view.
        // Leave software-decoder parallelism to VLC's CPU and codec limits.
        // A fixed two-worker cap also applied to high-bitrate fallback video.
        let native = VLCMediaPlayer(options: ["--vout=samplebufferdisplay", "--no-video-title-show", "--no-sub-autodetect-file"])
        // VLCKit returns its last interpolated time, normally refreshed only
        // once per second. Date each clock event where it arrives. Polling
        // that cached value on the party timer creates artificial drift.
        native.timeChangeUpdateInterval = 0.05
        native.minimalTimePeriod = 100_000
        notifications.append(NotificationCenter.default.addObserver(
            forName: VLCMediaPlayer.timeChangedNotification, object: native, queue: nil
        ) { @Sendable [weak self] _ in
            // The interpolation timer runs on main. Discontinuities and
            // preroll can post synchronously inside a libVLC operation.
            // Sending those posts through OperationQueue.main would wait
            // for the UI while the UI can be waiting for that same decoder.
            // The common-mode poll below picks up changes between ticks.
            guard Thread.isMainThread else { return }
            MainActor.assumeIsolated {
                guard let self, self.generation == attempt else { return }
                self.timeChanged()
            }
        })
        let surface: UIView
        if AVPictureInPictureController.isPictureInPictureSupported() {
            let output = LocalPlayerDrawable(frame: view.bounds)
            output.decoder = native
            output.command = { [weak self] command in
                guard let self, self.generation == attempt, self.authorized else { return }
                self.onPictureCommand?(command)
            }
            drawable = output
            surface = output
        } else {
            surface = UIView(frame: view.bounds)
        }
        surface.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        surface.backgroundColor = .black
        view.addSubview(surface)
        native.drawable = surface
        native.media = media
        stream = input
        player = native
        deadline = authorityDeadline
        self.authorization = authorization
        didPlay = false
        timer = Timer(timeInterval: 0.1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.generation == attempt else { return }
                self.observe()
            }
        }
        if let timer { RunLoop.main.add(timer, forMode: .common) }
        // Preroll paused so track discovery cannot play default commentary or
        // dialogue before the owner applies the shared selection policy.
        native.play()
        let readyDeadline = min(authorityDeadline, clock.now.advanced(by: .seconds(20)))
        do {
            while native.state != .paused {
                guard generation == attempt else { throw LocalMediaError.revoked }
                // A failed read, not the decoder, is why the preroll cannot finish.
                if let failure = Self.readFailure(input) { throw failure }
                guard clock.now < readyDeadline else { throw LocalMediaError.timedOut }
                guard native.state != .error else { throw LocalMediaError.invalidResponse }
                try await Task.sleep(for: .milliseconds(20))
            }
            guard authorization(), clock.now < authorityDeadline, generation == attempt else { throw LocalMediaError.revoked }
            // Inspect after paused discovery, before normal playback. No
            // subtitle change and no replacement of the decoder's selection.
            var initial = PlaybackSound()
            sampleTracks(native, into: &initial)
        } catch {
            if generation == attempt { invalidate() }
            source.invalidate()
            throw error
        }
    }
    public func renew(validFor lifetime: Duration) throws {
        guard authorized, lifetime > .zero else { invalidate(); throw LocalMediaError.revoked }
        deadline = clock.now.advanced(by: lifetime)
    }
    private var authorized: Bool {
        guard let deadline, authorization?() == true else { return false }
        return clock.now < deadline
    }
    public func play() throws {
        guard authorized, let player else { invalidate(); throw LocalMediaError.revoked }
        rebaseAudio(player)
        player.play()
    }
    public func pause() {
        priorAudio = nil
        player?.pause()
    }
    public func seek(seconds: Double) throws {
        guard authorized, let player else { invalidate(); throw LocalMediaError.revoked }
        guard seconds.isFinite, seconds >= 0, seconds < Double(Int64.max) / 1000 else { throw LocalMediaError.invalidRange }
        guard player.isSeekable else { throw LocalMediaError.notSeekable }
        priorAudio = nil
        let time = Int64(seconds * 1_000)
        // VLC counts the time of a clip from its beginning.
        if let interval, time >= interval.upperBound - interval.lowerBound { throw LocalMediaError.invalidRange }
        player.time = VLCTime(number: NSNumber(value: time))
        // Setting time can synchronously post the old clock before the
        // asynchronous seek lands. Require a subsequent native observation.
        synchronizationObservation = nil
        priorPoll = nil
    }

    private func timeChanged() {
        guard authorized, let player, player.state == .playing,
              let milliseconds = player.time.value?.doubleValue,
              milliseconds.isFinite, milliseconds >= 0, milliseconds < Double(UInt64.max) / 1000 else { return }
        let position = UInt64(milliseconds * 1000)
        if let last = synchronizationObservation, last.playing, last.positionUS == position { return }
        synchronizationObservation = .init(positionUS: position, durationUS: nil, playing: true, rate: Double(rate),
                                           observedAtContinuousUS: HostClock.sample().continuousUS, timingUncertaintyUS: 1_000)
    }

    public func setRate(_ value: Float) {
        guard authorized, let player, rate != value else { return }
        player.rate = value
        rate = value
    }

    // The acquisition envelope belongs only to this decoder. Do not change
    // the system output, the user's mute choice, or the idle AVPlayer.
    public func setGain(_ value: Float) {
        guard authorized else { return }
        gain = value
        applyGain()
    }
    private func applyGain() {
        guard gain != 1 || normalVolume != nil, let audio = player?.audio else { return }
        if normalVolume == nil {
            let volume = audio.volume
            guard volume >= 0 else { return } // audio output not installed yet
            normalVolume = volume
        }
        if let normalVolume { audio.volume = Int32((Float(normalVolume) * gain).rounded()) }
        if gain == 1 { normalVolume = nil }
    }
    private func rebaseAudio(_ player: VLCMediaPlayer) {
        let stats = player.media?.statistics
        priorAudio = AudioCounterSample(decoded: stats?.decodedAudio, played: stats?.playedAudioBuffers)
    }

    private func sampleTracks(_ player: VLCMediaPlayer, into sound: inout PlaybackSound) {
        let tracks = player.audioTracks
        sound.tracks = tracks.isEmpty ? .absent : .present
        let selected = tracks.first { $0.isSelected }
        sound.selection = selected == nil ? .unselected : .selected
        if !explicitAudioChoice, !tracks.isEmpty {
            let attempt = generation
            var next = recovery
            next.inspect(tracks: sound.tracks, selection: sound.selection,
                         selectedID: selected.map(trackID), now: clock.now,
                         candidate: { fallbackAudioID(self.selectionAudio([])) },
                         select: { try self.select(id: $0, audio: true) })
            guard generation == attempt else { return }
            recovery = next
        }
        sound.recovery = recovery.status
    }

    func sampleOutput(into sound: inout PlaybackSound, counters: Observation?) {
        guard authorized, let player else { return }
        sampleTracks(player, into: &sound)
        if let counters {
            let sample = AudioCounterSample(decoded: counters.hasStatistics ? counters.decodedAudio : nil,
                                            played: counters.hasStatistics ? counters.playedAudioBuffers : nil)
            sample.apply(after: counters.playing ? priorAudio : nil, to: &sound)
            priorAudio = counters.playing ? sample : nil
        }
        let output: VLCAudio? = player.audio
        sound.sampleLocalLevel(volume: output.map { Int($0.volume) }, isMuted: output?.isMuted)
    }

    public var audioTracks: [Track] { tracks(player?.audioTracks ?? []) }
    public var subtitleTracks: [Track] { tracks(player?.textTracks ?? []) }
    private func tracks(_ tracks: [VLCMediaPlayer.Track]) -> [Track] {
        tracks.map { Track(id: trackID($0), title: $0.trackName, name: $0.trackName, selected: $0.isSelected,
                           language: $0.language, channels: $0.audio?.channelsNumber) }
    }
    private func trackID(_ track: VLCMediaPlayer.Track) -> String {
        generation.uuidString + ":" + track.trackId
    }
    /// Feed actual native identities and metadata through the shared locale,
    /// commentary and subtitle policy. Output fit stays unknown until the host
    /// supplies physical route evidence; codec support is not speaker evidence.
    private func selectionAudio(_ preferences: [SelectionAudioTrack]) -> [SelectionAudioTrack] {
        audioTracks.map { track in
            let evidence = preferences.first(where: { $0.id == track.id })
            return SelectionAudioTrack(id: track.id, language: track.language ?? evidence?.language,
                                       channels: track.channels ?? evidence?.channels,
                                       isDefault: evidence?.isDefault ?? false, playable: evidence?.playable ?? true,
                                       role: resolvePlaybackAudioRole(reported: evidence?.role ?? .unknown, title: track.name),
                                       outputFit: evidence?.outputFit ?? .unknown)
        }
    }

    public func applyTrackPolicy(_ preferences: TrackSelectionInput) throws -> TrackSelectionDecision {
        guard authorized else { invalidate(); throw LocalMediaError.revoked }
        let audio = selectionAudio(preferences.audio)
        let own = subtitleTracks
        let subtitles = own.map { track in
            let evidence = preferences.subtitles.first(where: { $0.id == track.id })
            return SelectionSubtitleTrack(id: track.id, language: track.language ?? evidence?.language,
                                          isDefault: evidence?.isDefault ?? false, isForced: evidence?.isForced ?? false,
                                          hearingImpaired: evidence?.hearingImpaired ?? false, playable: evidence?.playable ?? true)
        } + preferences.subtitles.filter { one in !own.contains { $0.id == one.id } }
        let facts = TrackSelectionInput(
            preferredLanguage: preferences.preferredLanguage,
            preferredSubtitleLanguage: preferences.preferredSubtitleLanguage,
            preferredRegion: preferences.preferredRegion, subtitleMode: preferences.subtitleMode,
            audio: audio, subtitles: subtitles,
            currentAudioId: audioTracks.first(where: { $0.selected })?.id,
            currentSubtitleId: subtitleTracks.first(where: { $0.selected })?.id,
            manualAudioId: preferences.manualAudioId, manualAudioLanguage: preferences.manualAudioLanguage,
            manualSubtitleId: preferences.manualSubtitleId, manualSubtitleLanguage: preferences.manualSubtitleLanguage,
            manualSubtitlesOff: preferences.manualSubtitlesOff,
            preferAudioDescription: preferences.preferAudioDescription)
        let decision = selectPlaybackTracks(input: facts)
        if let id = decision.audioId { try selectAudio(id: id) }
        // Others are the caller's to bring: files that the decoder has not seen yet.
        try selectSubtitle(id: own.contains { $0.id == decision.subtitleId } ? decision.subtitleId : nil)
        return decision
    }

    /// Shows a subtitle file with the picture, unless something else is chosen before VLC has it. VLC lists it as one
    /// more track, whose identity this returns.
    public func addCatalogSubtitles(_ text: Data, fileExtension: String) async throws -> String {
        guard !text.isEmpty, text.count <= 4 * 1024 * 1024,
              ["ass", "ssa", "vtt", "srt"].contains(fileExtension)
        else { throw LocalMediaError.unavailableTrack }
        return try await addSubtitles(text, fileExtension: fileExtension)
    }

    func addSubtitles(_ text: Data, fileExtension: String) async throws -> String {
        guard authorized, let player else { invalidate(); throw LocalMediaError.revoked }
        let attempt = generation, before = subtitleChoice.turn
        let known = Set(player.textTracks.map(\.trackId))
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).\(fileExtension)")
        guard (try? text.write(to: file)) != nil else { throw LocalMediaError.unavailableTrack }
        subtitleFiles.append(file)
        guard player.addPlaybackSlave(file, type: .subtitle, enforce: true) == 0 else { throw LocalMediaError.unavailableTrack }
        for _ in 0..<100 {
            if let track = player.textTracks.first(where: { !known.contains($0.trackId) }).map(trackID) {
                try select(id: subtitleChoice.turn == before ? track : subtitleChoice.id, audio: false)
                return track
            }
            try await Task.sleep(for: .milliseconds(50))
            guard generation == attempt, authorized else { throw LocalMediaError.revoked }
        }
        throw LocalMediaError.unavailableTrack
    }
    public func selectAudio(id: String?) throws {
        try select(id: id, audio: true)
        explicitAudioChoice = true
        recovery = AudioSelectionRecovery()
        priorAudio = nil
    }
    public func selectSubtitle(id: String?) throws {
        try select(id: id, audio: false)
        subtitleChoice = (subtitleChoice.turn + 1, id)
    }
    private func select(id: String?, audio: Bool) throws {
        guard authorized, let player else { invalidate(); throw LocalMediaError.revoked }
        if let id {
            let tracks = audio ? player.audioTracks : player.textTracks
            guard let track = tracks.first(where: { trackID($0) == id }) else { throw LocalMediaError.unavailableTrack }
            track.isSelectedExclusively = true
        } else if audio { player.deselectAllAudioTracks() }
        else { player.deselectAllTextTracks() }
    }
    /// The authority owner calls this BEFORE retiring the bridge/account. It
    /// synchronously denies reads, clears the visible frame and detaches output.
    public func invalidate() {
        generation = UUID()
        notifications.cancel()
        synchronizationObservation = nil
        priorPoll = nil
        rate = 1
        normalVolume = nil
        gain = 1
        recovery = AudioSelectionRecovery()
        priorAudio = nil
        explicitAudioChoice = false
        deadline = nil
        interval = nil
        authorization = nil
        drawable?.retire()
        drawable = nil
        displayed?.forget()
        displayed = nil
        timer?.invalidate(); timer = nil
        stream?.close(); stream = nil
        if let player {
            player.pause()
            player.drawable = nil
            player.stop()
            retiring = player
        }
        player = nil
        for file in subtitleFiles { try? FileManager.default.removeItem(at: file) }
        subtitleFiles = []
        view.subviews.forEach { $0.removeFromSuperview() }
    }
    /// The source's failure once a read failed. The input stream stays failed
    /// from then on (`SeekableMediaReader`), so the decoder can only stop or
    /// fail on it: that is a read failure, never a decoder verdict or the end.
    private static func readFailure(_ stream: SeekableMediaInputStream?) -> LocalMediaError? {
        guard let stream, stream.streamStatus == .error else { return nil }
        return stream.streamError as? LocalMediaError ?? .unreachable
    }
    private func observe() {
        guard authorized, let player else { invalidate(); onFailure?(.revoked); return }
        if let failure = Self.readFailure(stream) { invalidate(); onFailure?(failure); return }
        if player.state == .error { invalidate(); onFailure?(.invalidResponse); return }
        if gain != 1 && normalVolume == nil { applyGain() }
        let media = player.media
        let stats = media?.statistics
        let milliseconds = player.time.value?.doubleValue ?? .nan
        let duration = media?.length.value?.doubleValue
        let durationUS = duration.flatMap { $0.isFinite && $0 > 0 && $0 < Double(UInt64.max) / 1000 ? UInt64($0 * 1000) : nil }
        let state = player.state
        let validTime = milliseconds.isFinite && milliseconds >= 0 && milliseconds < Double(UInt64.max) / 1000
        let position = validTime ? UInt64(milliseconds * 1000) : 0
        let now = HostClock.sample().continuousUS
        if state == .paused && validTime {
            // A paused clock is stationary and its interpolation timer stops.
            synchronizationObservation = .init(positionUS: position, durationUS: durationUS, playing: false,
                                               rate: 0, observedAtContinuousUS: now, timingUncertaintyUS: 1_000)
        } else if state == .playing, validTime, let previous = priorPoll, previous.position != position,
                  now > previous.time, now - previous.time <= 250_000,
                  synchronizationObservation?.positionUS != position,
                  (synchronizationObservation?.observedAtContinuousUS ?? 0) < previous.time {
            // VLCKit's interpolation timer runs in the default run-loop mode.
            // During touch tracking only raw decoder updates may arrive. A
            // changed timestamp belongs between these two common-mode polls.
            // Carry that interval as uncertainty instead of claiming the
            // precision of a timed callback or reporting a false stall.
            let half = (now - previous.time) / 2
            synchronizationObservation = .init(positionUS: position, durationUS: durationUS, playing: true,
                                               rate: Double(rate), observedAtContinuousUS: now - half,
                                               timingUncertaintyUS: half + 1_000)
        }
        priorPoll = state == .playing && validTime ? (now, position) : nil
        let advancing = synchronizationObservation.map {
            $0.playing && now >= $0.observedAtContinuousUS && now - $0.observedAtContinuousUS < 500_000
        } ?? false
        let clipUS = interval.map { ($0.upperBound - $0.lowerBound) * 1_000 }
        if let clipUS, state == .playing, advancing, position < clipUS { clipBegan = true }
        let playing = state == .playing && advancing && (clipUS == nil || clipBegan)
        if playing { didPlay = true }
        // Some of VLC's demuxers read on after the end of a clip.
        let clipOver = clipBegan && clipUS.map { position >= $0 } ?? false
        let ended = didPlay && (state == .stopped || clipOver)
        let observedGeneration = generation
        drawable?.observe(positionUS: position, durationUS: durationUS, playing: playing)
        let total = clipUS ?? durationUS
        onObservation?(Observation(positionUS: min(position, total ?? position), durationUS: total, playing: playing,
                                   decodedVideo: stats?.decodedVideo ?? 0, hasStatistics: stats != nil,
                                   decodedAudio: stats?.decodedAudio ?? 0,
                                   playedAudioBuffers: stats?.playedAudioBuffers ?? 0, readBytes: stats?.readBytes ?? 0,
                                   displayedPictures: stats?.displayedPictures ?? 0, lostPictures: stats?.lostPictures ?? 0,
                                   ended: ended))
        if ended, generation == observedGeneration { invalidate(); onEnd?() }
    }
}
#endif
