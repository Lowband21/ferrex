#if os(iOS)
import Foundation
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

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
    /// The player's own tracks for the subtitle files it was given, by their identity here.
    var files: [String: String] = [:]
    /// The viewer has seen or heard some of it.
    var played = false
    /// The question whose answer counts. Another one, or a choice of the viewer, makes it void.
    var question: UUID?
    /// Counts the viewer's choices of subtitles: a file fetched for one shows only until the next.
    private(set) var turn = 0

    init(file: UUID) throws {
        self.file = file
        playback = try FilmPlaybackHandle(mediaId: file.uuidString.lowercased())
    }

    func request(_ languages: FilmLanguages, at positionMS: UInt64) throws -> NativeRequest {
        try playback.request(device: FilmDevice(.current), languages: languages, positionMs: positionMS).native(content: false)
    }

    /// Nil when nothing came back.
    func answered(_ response: NativeResponse?) -> FilmAnswer {
        let answer = response.map {
            playback.answered(status: UInt16(clamping: $0.status), retryAfter: $0.header("Retry-After"), body: $0.body)
        } ?? playback.unanswered()
        if case .play(let start) = answer { self.start = start }
        return answer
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

    /// Whether only another stream has these subtitles. Nil for some that the server did not name.
    func choose(_ choice: FilmSubtitleChoice?) -> Bool {
        turn += 1
        question = nil
        return playback.chooseSubtitle(choice: choice)
    }
    /// The player shows them, or is about to.
    func chose(_ choice: FilmSubtitleChoice?) { subtitle = choice }
    /// It does not, and what it showed before goes on.
    func kept() { _ = playback.chooseSubtitle(choice: subtitle) }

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
        if start.stream != nil { return own.map { track in known.first { $0.name == track.title }?.track } }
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

    /// What the rule every Ferrex app shares needs to choose among the player's tracks and the files beside the film.
    func preferences(_ account: PlaybackCookieTicket.Defaults, _ languages: FilmLanguages,
                     audio: [NativePlaybackTrack], own: [NativePlaybackTrack]) -> TrackSelectionInput {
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
        return TrackSelectionInput(
            preferredLanguage: account.language, preferredSubtitleLanguage: nil, preferredRegion: account.region,
            subtitleMode: mode, audio: [],
            subtitles: known.map { id, one in
                SelectionSubtitleTrack(id: id, language: one?.language, isDefault: one?.isDefault ?? false,
                                       isForced: one?.forced ?? false, hearingImpaired: one?.hearingImpaired ?? false,
                                       playable: one?.commentary != true || one?.choice == subtitle)
            },
            currentAudioId: nil, currentSubtitleId: nil,
            manualAudioId: soundtrack.flatMap { chosen in zip(audio, indices(audio)).first { $0.1 == chosen }?.0.id },
            manualAudioLanguage: languages.audioLanguage,
            manualSubtitleId: subtitle.flatMap { chosen in known.first { $0.subtitle?.choice == chosen }?.id },
            manualSubtitleLanguage: languages.subtitleLanguage,
            // A player cannot hide what is part of the picture.
            manualSubtitlesOff: languages.subtitleMode == .off || start.drawn != nil)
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
