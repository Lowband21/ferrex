#if os(iOS)
import Foundation
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// What a viewer can know of how a film plays, and choose.
public struct NativeFilmView: Equatable, Sendable {
    public let details: [FilmDetail]
    /// Nil where there is nothing to choose from.
    public let scale: FilmScale?
    /// Everything that can play the title. Empty if that is one file.
    public var sources: [FilmSource]

    public init(details: [FilmDetail], scale: FilmScale?, sources: [FilmSource] = []) {
        self.details = details
        self.scale = scale
        self.sources = sources
    }
}

/// One film or episode from its launch to its end, through every form the server gives it. Which form that is, and
/// whether another one is worth a try, are ferrex-client-core's rules. This keeps what the owner needs between loads.
@MainActor
final class NativeFilm {
    let file: UUID
    private let playback: FilmPlaybackHandle
    /// What plays or is about to, with every subtitle the server knows of.
    private(set) var start = FilmStart(player: nil, stream: nil, note: nil, soundtracks: [], subtitles: [], drawn: nil)
    /// Chosen by hand: the soundtrack by its index in the file, and the subtitles once the player shows them.
    private var soundtrack: UInt32?
    private(set) var subtitle: FilmSubtitleChoice?
    /// The subtitles that the viewer wants. What plays may not have them yet.
    private var wanted: FilmSubtitleChoice?
    /// The player's own tracks for the subtitle files it was given, by their identity here.
    var files: [String: String] = [:]
    /// The viewer has seen or heard some of it.
    var played = false
    /// The question that waits for its answer. The next one makes it void.
    var question: UUID?
    /// Counts the viewer's choices of subtitles: a file fetched for one shows only until the next.
    private(set) var turn = 0
    /// The server has named something else while the film was still being loaded. That is what to load.
    var replaced = false
    /// It has refused the film instead, in these words.
    var refusal: String?
    /// It lets this account play no films. The shared rules take its answer for that of an older server.
    private(set) var notAllowed = false
    /// Where another cut begins, until it is loaded.
    private var beginning: UInt64?

    /// `last` was opened before this one from the same server. What it showed about the connection still holds.
    init(file: UUID, after last: NativeFilm? = nil) throws {
        self.file = file
        let media = file.uuidString.lowercased()
        playback = if let last { try last.playback.next(nowMs: Self.now, mediaId: media) } else { try FilmPlaybackHandle(mediaId: media) }
    }

    func request(_ languages: FilmLanguages, at positionMS: UInt64) throws -> NativeRequest {
        try playback.request(device: FilmDevice(.current), languages: languages, positionMs: positionMS).native(content: false)
    }

    /// Nil when nothing came back.
    func answered(_ response: NativeResponse?) -> FilmAnswer {
        notAllowed = response?.status == 403 && response?.header("X-Media-Error") == "playback-not-allowed"
        let before = source
        let answer = response.map {
            playback.answered(status: UInt16(clamping: $0.status), retryAfter: $0.header("Retry-After"), body: $0.body)
        } ?? playback.unanswered()
        if case .play(let start, let same) = answer {
            self.start = start
            beginning = start.startsAtMs
            if source != before {
                // Another file counts its tracks anew. What the viewer hears and reads goes on by its language.
                soundtrack = nil
                wanted = nil
            }
            if !same { chose() }
        }
        return answer
    }

    /// Where to begin instead of the place that was asked for, because that one is in another cut. Only the load after
    /// the answer goes by it: from then on the film has a place of its own.
    func takeBeginning() -> UInt64? {
        defer { beginning = nil }
        return beginning
    }

    /// The original, in the player that has not refused it yet.
    func useOriginal() {
        start = FilmStart(player: NativePlaybackEngine.local.playerName, stream: nil, note: nil, soundtracks: [],
                          subtitles: [], drawn: nil)
    }

    /// How long to wait before the server is asked again. Nil when nothing else is worth a try.
    func stopped(_ engine: NativePlaybackEngine, _ trouble: FilmTrouble, at positionMS: UInt64) -> Duration? {
        switch playback.stopped(player: engine.playerName, trouble: trouble, positionMs: positionMS) {
        case .ask(let seconds): .seconds(seconds)
        case .giveUp: nil
        }
    }

    /// Whether to ask the server for these subtitles. Nil for some that it did not name.
    func choose(_ choice: FilmSubtitleChoice?) -> Bool {
        turn += 1
        wanted = choice
        // An answer that is on its way does not know of them.
        return playback.chooseSubtitle(choice: choice) || question != nil
    }
    /// The player shows the subtitles that the viewer wants, or is about to.
    func chose() { subtitle = wanted }
    /// It does not, and what it showed before goes on.
    func kept() {
        wanted = subtitle
        _ = playback.chooseSubtitle(choice: subtitle)
    }

    /// How much of the film the viewer wants. Whether to ask the server for it.
    func choose(_ quality: FilmQuality) -> Bool { playback.chooseQuality(quality: quality) }

    /// The viewer wants the title from this file. The server hears of it with the next question.
    func pick(_ source: String) throws { try playback.pick(file: source) }
    /// The file that plays, which can be another one of the title than this film was opened with.
    var source: String { playback.file() }
    /// The same if it is another one. What is known about the times in its own file says nothing about that.
    var otherFile: String? { playback.playsOwnFile() ? nil : source }
    /// Its place is one in its own file, where others watch along or a channel plays: only that cut will do then. Whether
    /// to ask the server, because something else plays.
    func watchTogether(_ together: Bool) -> Bool { playback.watchTogether(together: together) }
    /// What would play if the viewer agreed, after the server has refused the film.
    var offer: FilmSource? { playback.offered().flatMap { file in playback.sources().first { $0.file == file } } }

    /// What the viewer should know about how the film plays, in a few words. Nil for the original.
    var note: String? { playback.note() }
    /// The connection carries less than the least that the server makes of a film.
    var tooSlow: Bool { playback.tooSlow() }
    /// The server refused the film only because it has too much to do.
    var busy: Bool { playback.busy() }

    /// `own` are the player's soundtracks, and `size` is that of its picture.
    func view(_ own: [NativePlaybackTrack], size: CGSize) -> NativeFilmView {
        let heard = zip(own, indices(own)).first { $0.0.selected }?.1
        let shown = size.width >= 1 && size.height >= 1
        let scale = playback.scale(width: shown ? UInt32(size.width) : nil, height: shown ? UInt32(size.height) : nil, speed: fastest)
        return NativeFilmView(details: playback.details(soundtrack: heard), scale: scale, sources: playback.sources())
    }

    // MARK: The connection

    /// The most bits a second in which the original came. The connection carries at least that.
    private var fastest: UInt64?
    private var last: (ms: UInt64, bytes: UInt64)?

    /// How the film loads, once a second while it should play, and what to do about it.
    func loads(_ loading: FilmLoading) -> FilmAdvice {
        let now = Self.now
        // A stream comes no faster than the server makes it.
        let came = start.stream == nil ? loading.received : nil
        if let came, let last, came > last.bytes, now > last.ms {
            fastest = max(fastest ?? 0, (came - last.bytes) * 8000 / (now - last.ms))
        }
        last = came.map { (now, $0) }
        return playback.loading(nowMs: now, loading: loading)
    }
    /// What came of the original in this time. Whether the server is to be asked.
    func measured(bytes: UInt64, ms: UInt64) -> Bool { playback.measured(nowMs: Self.now, bytes: bytes, ms: ms) }
    /// The most bits a second that the viewer allows on this connection. `loads` says when the server is to be asked.
    func allow(_ bitsPerSecond: UInt64?) { playback.allow(limit: bitsPerSecond) }
    /// The phone is on another network now. What the last one carried says nothing about it.
    func moved() {
        fastest = nil
        last = nil
        playback.moved()
    }
    private static var now: UInt64 { HostClock.sample().continuousUS / 1000 }

    /// Tells the server that the viewer has left. It would notice by itself, only later.
    func closing() -> NativeRequest? {
        guard var request = try? playback.closed()?.native(content: false) else { return nil }
        request.evidence = []
        return request
    }

    // MARK: Soundtracks

    /// The index in the file of each of the player's own soundtracks. A stream names them. An original file has only
    /// their order to go by.
    private func indices(_ own: [NativePlaybackTrack]) -> [UInt32?] {
        let known = start.soundtracks
        if start.stream != nil {
            return own.map { track in
                guard let title = track.title, !title.isEmpty else { return nil }
                let matching = known.filter { $0.name == title }
                return matching.count == 1 ? matching.first?.track : nil
            }
        }
        return known.count == own.count ? known.map(\.track) : own.map { _ in nil }
    }

    /// The viewer chose this one of the player's soundtracks.
    func hears(_ id: String, among own: [NativePlaybackTrack]) {
        soundtrack = zip(own, indices(own)).first { $0.0.id == id }?.1
        playback.chooseSoundtrack(track: soundtrack)
    }

    // MARK: Subtitles

    /// The server's word for the player's own subtitles, in the same way.
    private func listed(_ own: [NativePlaybackTrack]) -> [FilmSubtitle?] {
        let inside = start.subtitles.filter { if case .player = $0.source { true } else { false } }
        if start.stream != nil { return own.map { track in inside.first { $0.source == .player(name: track.title) } } }
        return inside.count == own.count ? inside : own.map { _ in nil }
    }

    /// Those that are not in what plays: files beside the film, and what only another stream has.
    private var elsewhere: [(id: String, subtitle: FilmSubtitle)] {
        start.subtitles.enumerated().compactMap { index, one in
            if case .player = one.source { nil } else { ("film:\(index)", one) }
        }
    }

    /// A subtitle from the menu, as the server knows it.
    func known(_ id: String, among own: [NativePlaybackTrack]) -> FilmSubtitle? {
        let own = own.filter { !files.values.contains($0.id) }
        return elsewhere.first { $0.id == id }?.subtitle ?? zip(own, listed(own)).first { $0.0.id == id }?.1
    }

    /// The player's own subtitles and those from elsewhere, as one menu.
    func menu(_ own: [NativePlaybackTrack]) -> [NativePlaybackTrack] {
        let shown = own.first(where: \.selected)?.id
        let inside = own.filter { !files.values.contains($0.id) }
        return zip(inside, listed(inside)).map { track, known in
            var track = track
            if let known { track.name = known.name }
            return track
        } + elsewhere.map { id, one in
            NativePlaybackTrack(id: id, name: one.name,
                                selected: one.choice == start.drawn || files[id].map { $0 == shown } ?? false,
                                language: one.language, channels: nil)
        }
    }

    /// Brings a subtitle file from beside the film to the decoder, which lists it as one more track. VLC takes files, not
    /// addresses. `wanted`: nothing else was chosen, and the same thing still plays.
    func show(_ id: String, in engine: LocalPlaybackEngine, through lease: PlaybackCookieLease?,
              wanted: @MainActor () -> Bool) async throws {
        if let track = files[id] { return try engine.selectSubtitle(id: track) }
        guard case .file(let address, let format)? = known(id, among: [])?.source, let lease else {
            throw LocalMediaError.unavailableTrack
        }
        let (text, answer) = try await lease.fetch(address, limit: 16 << 20)
        guard wanted() else { throw LocalMediaError.revoked }
        guard answer.statusCode == 200 else { throw LocalMediaError.unavailableTrack }
        files[id] = try await engine.addSubtitles(text, fileExtension: format == .ass ? "ass" : "srt")
    }

    /// What the rule every Ferrex app shares needs to choose among the player's tracks and the files beside the film.
    func preferences(_ account: PlaybackCookieTicket.Defaults, _ languages: FilmLanguages,
                     audio: [NativePlaybackTrack], own: [NativePlaybackTrack],
                     dialogue: String? = nil, outputChannels: UInt16? = nil) -> TrackSelectionInput {
        let capacity = UInt32(outputChannels ?? FilmDeviceFacts.outputChannels)
        let mapped = zip(audio, indices(audio))
        let sounds = mapped.map { track, index -> SelectionAudioTrack in
            let source = start.soundtracks.first { $0.track == index }
            let channels = track.channels ?? source?.channels.map { UInt32($0) }
            let role = sourceAudioRole(native: .unknown, title: source?.title,
                                       commentary: source?.commentary ?? false,
                                       visualImpaired: source?.visualImpaired ?? false,
                                       matchesDefault: source?.matchesDefault ?? false)
            return SelectionAudioTrack(id: track.id, language: track.language ?? source?.language,
                                       channels: channels, isDefault: source?.isDefault ?? false, playable: true,
                                       role: resolvePlaybackAudioRole(reported: role, title: track.title ?? track.name),
                                       outputFit: channels.map { $0 <= capacity ? .native : .downmix } ?? .unknown)
        }
        let mode: SubtitleMode = switch languages.subtitleMode {
        case .auto?: .auto
        case .on?: .on
        case .off?: .off
        // Whoever chose a language wants to see it.
        case nil: languages.subtitleLanguage == nil ? account.mode : .on
        }
        let files = elsewhere.filter { if case .file = $0.subtitle.source { true } else { false } }
        var known: [(id: String, subtitle: FilmSubtitle?)] = zip(own, listed(own)).map { ($0.id, $1) }
        known += files.map { ($0.id, $0.subtitle) }
        // A series remembers languages. Both engines assign new IDs for every file.
        let choice: DialogueSelection? = {
            guard let dialogue, soundtrack == nil, subtitle == nil, wanted == nil, start.drawn == nil,
                  languages.audioLanguage == nil, languages.subtitleLanguage == nil, languages.subtitleMode == nil
            else { return nil }
            let sound = zip(audio, sounds).compactMap { track, facts -> DialogueTrack? in
                guard facts.role != .commentary && facts.role != .description else { return nil }
                return DialogueTrack(id: track.id, language: facts.language, title: track.title ?? track.name,
                                     preferred: facts.isDefault, forced: false)
            }
            let reading = known.compactMap { id, one -> DialogueTrack? in
                guard one?.commentary != true else { return nil }
                let native = own.first { $0.id == id }
                return DialogueTrack(id: id, language: one?.language ?? native?.language,
                                     title: one?.title ?? native?.title ?? one?.name ?? native?.name,
                                     preferred: one?.isDefault ?? native?.selected ?? false, forced: one?.forced ?? false)
            }
            return selectDialogue(code: dialogue, audio: sound, subtitles: reading)
        }()
        return TrackSelectionInput(
            preferredLanguage: account.language, preferredSubtitleLanguage: nil, preferredRegion: account.region,
            subtitleMode: mode, audio: sounds,
            subtitles: known.map { id, one in
                SelectionSubtitleTrack(id: id, language: one?.language, isDefault: one?.isDefault ?? false,
                                       isForced: one?.forced ?? false, hearingImpaired: one?.hearingImpaired ?? false,
                                       playable: one?.commentary != true || one?.choice == subtitle)
            },
            currentAudioId: nil, currentSubtitleId: nil,
            manualAudioId: soundtrack.flatMap { chosen in mapped.first { $0.1 == chosen }?.0.id },
            manualAudioLanguage: languages.audioLanguage ?? sounds.first { $0.id == choice?.audio }?.language,
            manualSubtitleId: subtitle.flatMap { chosen in known.first { $0.subtitle?.choice == chosen }?.id }
                ?? choice?.subtitle,
            manualSubtitleLanguage: languages.subtitleLanguage,
            // A player cannot hide what is part of the picture.
            manualSubtitlesOff: languages.subtitleMode == .off || start.drawn != nil ||
                (choice != nil && choice?.subtitle == nil),
            preferAudioDescription: languages.preferAudioDescription)
    }
}

extension PlaybackCookieTicket.Defaults {
    var mode: SubtitleMode {
        switch subtitleMode {
        case "on": .on
        case "off": .off
        default: .auto
        }
    }
}

extension FilmSubtitle {
    var name: String {
        if let title { return title }
        let spoken = language.flatMap { Locale.current.localizedString(forIdentifier: $0) } ?? "Subtitles"
        let kinds = [forced ? "forced" : nil, hearingImpaired ? "SDH" : nil, commentary ? "commentary" : nil].compactMap { $0 }
        return kinds.isEmpty ? spoken : "\(spoken) (\(kinds.joined(separator: ", ")))"
    }
}
#endif
