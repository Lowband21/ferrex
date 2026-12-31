#if os(iOS)
import AVFoundation
import Foundation
import Observation
import UIKit
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// A film that has played to its end in this session, the way it played last: its form, its sound and its subtitles.
@MainActor
public final class NativePlayedFilm {
    let film: NativeFilm
    let request: NativePlaybackRequest
    /// The file of the title that was on the screen.
    let source: String
    /// Chosen by hand, or for the whole device.
    let languages: FilmLanguages
    let account: PlaybackCookieTicket.Defaults?
    let dialogue: String?
    /// The replay that has asked the server last. Its answers do not say which question they are for, so the next one
    /// waits until this one has heard.
    fileprivate var opening: Task<Void, Never>?
    public var file: UUID { request.file }

    init(film: NativeFilm, request: NativePlaybackRequest, languages: FilmLanguages,
         account: PlaybackCookieTicket.Defaults?, dialogue: String?) {
        self.film = film
        self.request = request
        source = film.source
        self.languages = languages
        self.account = account
        self.dialogue = dialogue
    }
}

/// A few seconds of such a film once more, beside the item that is loaded or after it.
///
/// It has its own player, its own ticket and its own question to the server. It is no viewing: nothing here can write
/// progress or a checkpoint, the lock screen does not know it, and the item beside it stays where it is. The owner ends
/// it with the first command to that item, with the next one that is loaded, and when the sound, the screen or the
/// access goes away.
@MainActor
@Observable
public final class NativeExcerpt {
    public enum Phase: Equatable, Sendable {
        case opening, playing, paused
        /// It played to its end, or was ended.
        case ended
        case failed
    }

    /// No replay is longer.
    public static let longestMS: UInt64 = 6_000

    /// What it needs of the session, all of it bound to the present access.
    struct Access {
        let lifetime: NativeResourceLifetime
        let send: @MainActor (NativeRequest) async throws -> NativeResponse
        let endpoint: @MainActor () throws -> NativeMediaEndpoint
        let ticket: @MainActor () async throws -> PlaybackCookieTicket
        /// False when the system does not give the sound.
        let sound: @MainActor (NativePlaybackEngine) -> Bool
        /// Tells the server that nobody watches this any more.
        let close: @MainActor (NativeFilm) -> Void
        let ended: @MainActor (NativeExcerpt) -> Void
    }

    public private(set) var phase = Phase.opening
    public private(set) var elapsedMS: UInt64 = 0
    /// Its own picture is on the screen and moves.
    public var pictured: Bool { shown && started && !over }
    private var shown = false
    private var started = false
    public private(set) var engine: NativePlaybackEngine?
    public let lengthMS: UInt64
    /// What to show: `player` for the primary engine, `surface` for the local one.
    @ObservationIgnored public let player = AVPlayer()
    public var surface: UIView? { local?.engine.view }

    @ObservationIgnored private let played: NativePlayedFilm
    @ObservationIgnored private let startMS: UInt64
    @ObservationIgnored private let access: Access
    @ObservationIgnored private var transport: CookiePlaybackTransport?
    @ObservationIgnored private var local: LocalPlaybackTransport?
    @ObservationIgnored private let tracks = AVPlaybackTrackAdapter()
    @ObservationIgnored private let finishes = NativeNotificationSubscriptions()
    @ObservationIgnored private var opening: Task<Void, Never>?
    @ObservationIgnored private var watch: Task<Void, Never>?
    @ObservationIgnored private var asked = false
    /// Tenths of a second without anything new. Counted, because the time an app is suspended does not count.
    @ObservationIgnored private var quiet = 0

    init(of played: NativePlayedFilm, fromMS startMS: UInt64, lengthMS: UInt64, access: Access) {
        self.played = played
        self.startMS = startMS
        self.lengthMS = lengthMS
        self.access = access
    }

    func begin() {
        let before = played.opening
        opening = Task { @MainActor [weak self] in
            await before?.value
            do { try await self?.open() } catch { self?.end(.failed) }
        }
        played.opening = opening
        watch = Task { @MainActor [weak self] in
            while (try? await Task.sleep(for: .milliseconds(100))) != nil {
                guard let self, !self.over else { return }
                self.look()
            }
        }
    }

    public func stop() { end(.ended) }

    public func pause() {
        guard phase == .playing else { return }
        phase = .paused
        if engine == .local { local?.engine.pause() } else { transport?.pause() }
    }

    public func resume() {
        guard phase == .paused, let engine else { return }
        do {
            try play(engine)
            phase = .playing
        } catch { end(.failed) }
    }

    /// The view that shows `player` has a picture of it, perhaps before it starts.
    public func primaryDisplayReady() {
        if engine == .primary, !over { shown = true }
    }

    private var over: Bool { phase == .ended || phase == .failed }

    private func end(_ outcome: Phase) {
        guard !over else { return }
        phase = outcome
        // While the server is asked it goes on until the answer: that names what the server has to stop.
        if asked { opening?.cancel() }
        opening = nil
        watch?.cancel()
        watch = nil
        finishes.cancel()
        tracks.invalidate()
        transport?.invalidate()
        local?.invalidate()
        if asked { access.close(played.film) }
        access.ended(self)
    }

    private func requireCurrent() throws {
        guard !over, access.lifetime.isCurrent else { throw PlaybackTransportError.staleAuthority }
        try Task.checkCancellation()
    }

    /// The server is asked again how to play the film: the stream it played as is over, and may have been made for
    /// another place in it.
    private func open() async throws {
        try requireCurrent()
        let film = played.film
        film.files = [:]
        let request = try film.request(played.languages, at: startMS)
        let response = try? await access.send(request)
        guard !over else {
            // The server is at work on what nobody will see.
            if response != nil {
                _ = film.answered(response)
                access.close(film)
            }
            return
        }
        try requireCurrent()
        guard case .play = film.answered(response), !film.notAllowed else { throw PlaybackTransportError.ticketUnavailable }
        asked = true
        // Another file can have something else at this place.
        guard film.source == played.source else { throw PlaybackTransportError.ticketUnavailable }
        let engine = try NativePlaybackEngine(playerName: film.start.player) ?? chosen()
        if engine == .local { try await openLocal(film) } else { try await openPrimary(film) }
        try requireCurrent()
        try play(engine)
    }

    /// Without the server's word, by the same rule as the film itself.
    private func chosen() throws -> NativePlaybackEngine {
        switch choosePlaybackEngine(facts: played.request.facts).engine {
        case .primary: .primary
        case .local: .local
        case .unplayable: throw PlaybackTransportError.streamFailed
        }
    }

    private func play(_ engine: NativePlaybackEngine) throws {
        guard access.sound(engine) else { throw PlaybackTransportError.staleAuthority }
        started = true
        if engine == .local { try local?.engine.play() } else { player.play() }
    }

    private func openPrimary(_ film: NativeFilm) async throws {
        let transport = CookiePlaybackTransport(player: player)
        self.transport = transport
        engine = .primary
        transport.onAuthorityLoss = { [weak self] _ in self?.end(.failed) }
        try await transport.replace(endpoint: access.endpoint(), stream: film.start.stream, ticketSource: access.ticket)
        try requireCurrent()
        guard let item = player.currentItem else { throw PlaybackTransportError.streamFailed }
        item.forwardPlaybackEndTime = CMTime(value: Int64(startMS + lengthMS), timescale: 1_000)
        finishes.append(NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification,
                                                               object: item, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.end(.ended) }
        })
        guard await transport.begin(at: CMTime(value: Int64(startMS), timescale: 1_000)) == true else {
            throw PlaybackTransportError.streamFailed
        }
        try requireCurrent()
        let lifetime = access.lifetime
        try? await tracks.prepareAudio(item: item, authorization: { lifetime.isCurrent }, inspectPlain: false)
        try? await tracks.prepareSubtitles(for: item)
        try requireCurrent()
        if let account = played.account {
            // Without a decision AVPlayer keeps its own.
            _ = try? tracks.applyTrackPolicy(film.preferences(account, played.languages, audio: tracks.audioTracks,
                                                              own: tracks.subtitleTracks, dialogue: played.dialogue))
        }
    }

    private func openLocal(_ film: NativeFilm) async throws {
        let local = LocalPlaybackTransport(engine: LocalPlaybackEngine())
        self.local = local
        engine = .local
        local.onAuthorityLoss = { [weak self] _ in self?.end(.failed) }
        local.engine.onObservation = { [weak self] value in
            guard let self, !self.over, self.started else { return }
            if value.displayedPictures > 0, !self.shown { self.shown = true }
            if value.playing { self.moved(toMS: Double(value.positionUS) / 1_000) }
            if value.ended { self.end(.ended) }
        }
        try await local.replace(endpoint: access.endpoint(), clip: startMS..<(startMS + lengthMS), ticketSource: access.ticket)
        try requireCurrent()
        guard let account = played.account else { return }
        let engine = local.engine
        let wishes = film.preferences(account, played.languages, audio: engine.audioTracks, own: engine.subtitleTracks,
                                      dialogue: played.dialogue)
        guard let chosen = (try? engine.applyTrackPolicy(wishes))?.subtitleId,
              case .file? = film.known(chosen, among: [])?.source else { return }
        // It does not wait for a file, as the film did not.
        Task { @MainActor [weak self] in
            try? await film.show(chosen, in: engine, through: local.lease) { self?.over == false }
        }
    }

    private func look() {
        if engine == .primary, started, let item = player.currentItem, item.status == .readyToPlay {
            moved(toMS: player.currentTime().seconds * 1_000 - Double(startMS))
        }
        guard phase != .paused else { quiet = 0; return }
        // VLC drops a play that comes before it has come to rest.
        if engine == .local, phase == .playing, local?.engine.isPaused == true { try? local?.engine.play() }
        quiet += 1
        if quiet > (phase == .opening ? 200 : 100) { end(.failed) }
    }

    private func moved(toMS place: Double) {
        guard place.isFinite, place >= 1, !over else { return }
        let next = min(UInt64(place), lengthMS)
        guard next > elapsedMS else { return }
        elapsedMS = next
        quiet = 0
        if phase == .opening { phase = .playing }
    }
}
#endif
