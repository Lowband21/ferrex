#if os(iOS)
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi
import XCTest
@testable import FerrexFoundation

/// The subtitle menu puts the player's own tracks and what the server knows of the film together.
@MainActor
final class NativeFilmTests: XCTestCase {
    private func film(stream: Bool = false, subtitles: [[String: Any]], drawn: [String: Any]? = nil) throws -> NativeFilm {
        let film = try NativeFilm(file: UUID())
        try answer(film, stream: stream, ["subtitles": subtitles, "subtitle": drawn as Any?].compactMapValues { $0 })
        return film
    }
    /// The server's answer to what the film asks for next. Returns the question.
    @discardableResult
    private func answer(_ film: NativeFilm, stream: Bool, _ more: [String: Any]) throws -> [String: Any] {
        let session = UUID().uuidString.lowercased()
        var answer: [String: Any] = ["session": session, "player": "vlckit", "method": stream ? "video_converted" : "original",
                                     "subtitles": [Any](), "qualities": ["original"]]
        if stream { answer["stream"] = "?transcode_session=\(session)&asset=main.m3u8" }
        let question = try film.request(nothing, at: 0)
        guard case .play = film.answered(NativeResponse(status: 200, body: try JSONSerialization.data(
            withJSONObject: ["status": "success", "data": answer.merging(more) { $1 }]))) else { throw LocalMediaError.invalidResponse }
        guard case .json(let asked)? = question.body else { throw LocalMediaError.invalidResponse }
        return try XCTUnwrap(JSONSerialization.jsonObject(with: asked) as? [String: Any])
    }
    private let nothing = FilmLanguages(audioLanguage: nil, subtitleLanguage: nil, subtitleMode: nil)
    private func track(_ id: String, title: String? = nil, selected: Bool = false) -> NativePlaybackTrack {
        NativePlaybackTrack(id: id, title: title, name: "Track \(id)", selected: selected, language: nil, channels: nil)
    }

    /// A film that plays tries again without its next ticket or stream, and says why once it has to stop.
    func testAnErrorOfTheServerIsNotTakenForItsAbsence() {
        XCTAssertEqual(FilmTrouble(ticket: PlaybackTransportError.ticketUnavailable), .network)
        XCTAssertEqual(FilmTrouble(ticket: PlaybackTransportError.ticketRefused(status: 503)),
                       .refused(status: 503, mediaError: "internal"))
        for error in [PlaybackTransportError.ticketRefused(status: 404), .expired, .staleAuthority] {
            XCTAssertNil(FilmTrouble(ticket: error), "\(error)")
        }
        XCTAssertNil(FilmTrouble.network.refusal)
        XCTAssertNil(FilmTrouble.refused(status: 502, mediaError: nil).refusal, "a proxy says so for a server that is away")
        XCTAssertEqual(FilmTrouble.refused(status: 503, mediaError: "library-offline").refusal, 503)
        XCTAssertEqual(FilmTrouble.refused(status: 404, mediaError: nil).refusal, 404)
    }

    func testSeriesLanguagesResolveAgainstEachFileAndRespectManualChoices() throws {
        let film = try NativeFilm(file: UUID())
        let account = PlaybackCookieTicket.Defaults(language: "en", region: nil, subtitleMode: "auto")
        func native(_ id: String, _ language: String, _ title: String) -> NativePlaybackTrack {
            NativePlaybackTrack(id: id, title: title, name: title, selected: false, language: language, channels: nil)
        }
        let dub = native("dub", "en", "English"), original = native("original", "ja", "Japanese")
        let signs = native("signs", "en", "Signs & Songs"), full = native("all", "eng", "Full dialogue")
        let first = film.preferences(account, nothing, audio: [dub, original], own: [signs, full], dialogue: "ja/en")
        XCTAssertNil(first.manualAudioId)
        XCTAssertEqual(selectPlaybackTracks(input: first).audioId, "original")
        XCTAssertEqual(first.manualSubtitleId, "all")
        let next = film.preferences(account, nothing, audio: [original, dub], own: [full, signs], dialogue: "en/en")
        XCTAssertEqual(selectPlaybackTracks(input: next).audioId, "dub")
        XCTAssertEqual(next.manualSubtitleId, "signs")
        let fallback = film.preferences(account, nothing, audio: [original], own: [signs, full], dialogue: "en/en")
        XCTAssertEqual(fallback.manualSubtitleId, "all")
        let custom = FilmLanguages(audioLanguage: "ja", subtitleLanguage: nil, subtitleMode: .off)
        let explicit = film.preferences(account, custom, audio: [dub, original], own: [signs, full], dialogue: "en/en")
        XCTAssertNil(explicit.manualAudioId)
        XCTAssertTrue(explicit.manualSubtitlesOff)
    }

    func testOnlyConfirmedStereoReplacesTheDefaultAndDescriptionsRemainAvailable() throws {
        let account = PlaybackCookieTicket.Defaults(language: "en", region: nil, subtitleMode: "auto")
        let file = [track("surround"), track("stereo", selected: true), track("description")]
        for verified in [false, true] {
            let film = try NativeFilm(file: UUID())
            let sounds: [[String: Any]] = [
                ["index": 1, "language": "eng", "channels": 6, "default": true],
                ["index": 2, "language": "en", "channels": 2, "matches_default": verified],
                ["index": 3, "language": "en", "channels": 2, "visual_impaired": true],
            ]
            try answer(film, stream: false, ["source": ["audio": sounds]])
            func selected(_ channels: UInt16, described: Bool = false) -> String? {
                let languages = FilmLanguages(audioLanguage: nil, subtitleLanguage: nil, subtitleMode: nil,
                                              preferAudioDescription: described)
                let input = film.preferences(account, languages, audio: file, own: [], outputChannels: channels)
                return selectPlaybackTracks(input: input).audioId
            }
            XCTAssertEqual(selected(2), verified ? "stereo" : "surround")
            XCTAssertEqual(selected(6), "surround")
            XCTAssertEqual(selected(6, described: true), "description")
            film.hears("stereo", among: file)
            XCTAssertEqual(selected(6, described: true), "stereo")
        }
    }

    func testPlaylistLabelsMustMatchOneSourceBeforeBorrowingItsRole() throws {
        let film = try NativeFilm(file: UUID())
        let sources: [[String: Any]] = [
            ["index": 1, "title": "Commentary"],
            ["index": 2, "visual_impaired": true],
            ["index": 3, "default": true],
        ]
        func roles(_ name: String) throws -> [AudioTrackRole] {
            try answer(film, stream: true, ["source": ["audio": sources], "audio": [
                ["track": 3, "name": "Main", "codec": "aac", "channels": 6, "original": false],
                ["track": 1, "name": "English", "codec": "aac", "channels": 2, "original": false],
                ["track": 2, "name": name, "codec": "aac", "channels": 2, "original": false],
            ]])
            let account = PlaybackCookieTicket.Defaults(language: "en", region: nil, subtitleMode: "auto")
            let own = [track("a", title: "English"), track("b", title: "English 2"), track("c")]
            return film.preferences(account, nothing, audio: own, own: []).audio.map(\.role)
        }
        XCTAssertEqual(try roles("English 2"), [.commentary, .description, .unknown])
        XCTAssertEqual(try roles("English"), [.unknown, .unknown, .unknown])
    }

    func testAFileListsItsTracksInTheServersWordsAndEveryFileBesideItOnce() throws {
        let film = try film(subtitles: [
            ["choice": ["track": 2], "language": "eng", "hearing_impaired": true, "delivery": ["from": "player"]],
            ["choice": ["track": 3], "language": "ger", "commentary": true, "delivery": ["from": "player"]],
            ["choice": ["file": "film.fr.srt"], "language": "fr", "forced": true,
             "delivery": ["from": "file", "address": "?subtitle=film.fr.srt&format=srt", "format": "srt"]],
        ])
        let own = [track("1", selected: true), track("2")]
        XCTAssertEqual(film.menu(own).map(\.name), ["English (SDH)", "German (commentary)", "French (forced)"])
        XCTAssertEqual(film.menu(own).map(\.selected), [true, false, false])

        // VLC calls the file it was given a track of its own.
        film.files[film.menu(own)[2].id] = "3"
        let later = film.menu([track("1"), track("2"), track("3", selected: true)])
        XCTAssertEqual(later.map(\.name), ["English (SDH)", "German (commentary)", "French (forced)"])
        XCTAssertEqual(later.map(\.selected), [false, false, true])

        // It counts them in another way than the server: better no name than a wrong one.
        XCTAssertEqual(film.menu([track("1")]).map(\.name), ["Track 1", "French (forced)"])
    }

    func testAStreamsTracksAreFoundByNameAndADrawnOneIsOn() throws {
        let film = try film(stream: true, subtitles: [
            ["choice": ["track": 2], "language": "en", "title": "Signs", "delivery": ["from": "player", "name": "Signs"]],
            ["choice": ["track": 3], "language": "en", "title": "Dialogue", "delivery": ["from": "player", "name": "Dialogue"]],
            ["choice": ["track": 4], "language": "de", "delivery": ["from": "server"]],
        ], drawn: ["track": 4])
        let menu = film.menu([track("1", title: "Dialogue"), track("2", title: "Signs")])
        XCTAssertEqual(menu.map(\.name), ["Dialogue", "Signs", "German"])
        XCTAssertEqual(menu.map(\.selected), [false, false, true])
        XCTAssertEqual(film.known("1", among: [track("1", title: "Dialogue")])?.choice, .track(3))
        // Two lines on top of each other help nobody.
        let account = PlaybackCookieTicket.Defaults(language: "en", region: nil, subtitleMode: "on")
        XCTAssertTrue(film.preferences(account, nothing, audio: [], own: [track("1", title: "Dialogue")]).manualSubtitlesOff)
    }

    /// Two in one language, of which the language alone would find the wrong one.
    func testAChosenSoundtrackStaysTheSameInEveryForm() throws {
        let account = PlaybackCookieTicket.Defaults(language: "en", region: nil, subtitleMode: "auto")
        let film = try NativeFilm(file: UUID())
        try answer(film, stream: false, ["source": ["audio": [["index": 1], ["index": 3]]]])
        let inFile = [track("a"), track("b", title: "Director")]
        XCTAssertNil(film.preferences(account, nothing, audio: inFile, own: []).manualAudioId)
        film.hears("b", among: inFile)

        let question = try answer(film, stream: true, ["audio": [
            ["track": 1, "name": "English", "codec": "aac", "channels": 2, "original": false],
            ["track": 3, "name": "English 2", "codec": "aac", "channels": 2, "original": false],
        ]])
        XCTAssertEqual(question["audio"] as? Int, 3)
        let inStream = [track("1", title: "English"), track("2", title: "English 2")]
        XCTAssertEqual(film.preferences(account, nothing, audio: inStream, own: []).manualAudioId, "2")
        film.hears("1", among: inStream)

        try answer(film, stream: false, ["source": ["audio": [["index": 1], ["index": 3]]]])
        XCTAssertEqual(film.preferences(account, nothing, audio: inFile, own: []).manualAudioId, "a")
        // A player that counts them in another way: better none than a wrong one.
        XCTAssertNil(film.preferences(account, nothing, audio: [track("a")], own: []).manualAudioId)
    }

    func testAPickGoesOutOnceAndAnotherFileHasTracksAndAPlaceOfItsOwn() throws {
        let account = PlaybackCookieTicket.Defaults(language: "en", region: nil, subtitleMode: "auto")
        let film = try NativeFilm(file: UUID())
        let own = film.file.uuidString.lowercased(), bob = UUID().uuidString.lowercased()
        func playing(_ file: String, _ more: [String: Any] = [:]) -> [String: Any] {
            let sources = [(own, "This server"), (bob, "Uncle Bob")].map { ["file": $0, "name": $1, "plays": $0 == file] as [String: Any] }
            return more.merging(["sources": sources, "source": ["audio": [["index": 1], ["index": 3]]]]) { $1 }
        }
        XCTAssertNil(film.otherFile)
        try answer(film, stream: false, playing(own))
        XCTAssertEqual(film.source, own)
        XCTAssertNil(film.otherFile)
        XCTAssertEqual(film.view([], size: .zero).sources.map(\.plays), [true, false])
        let tracks = [track("a"), track("b")]
        film.hears("b", among: tracks)

        try film.pick(bob)
        XCTAssertEqual(film.source, own, "It plays until the server has another answer")
        let question = try answer(film, stream: false, playing(bob, ["starts_at": 12.5]))
        XCTAssertEqual(question["pick"] as? String, bob)
        XCTAssertEqual(film.source, bob)
        XCTAssertEqual(film.otherFile, bob)
        XCTAssertNil(film.preferences(account, nothing, audio: tracks, own: []).manualAudioId, "That was a track of the other file")
        XCTAssertEqual(film.takeBeginning(), 12_500)
        XCTAssertNil(film.takeBeginning(), "Only the first load begins there")
        XCTAssertNil(try answer(film, stream: false, playing(bob, ["starts_at": 12.5]))["pick"])
        XCTAssertNil(film.takeBeginning())
    }

    func testWhereOthersWatchAlongOnlyTheCutOfTheTitlesOwnFileWillDo() throws {
        let film = try NativeFilm(file: UUID())
        let own = film.file.uuidString.lowercased(), bob = UUID().uuidString.lowercased()
        func playing(_ file: String) -> [String: Any] {
            ["sources": [own, bob].map { ["file": $0, "name": "One", "plays": $0 == file] as [String: Any] }]
        }
        try answer(film, stream: false, playing(bob))
        XCTAssertEqual(film.otherFile, bob)
        XCTAssertTrue(film.watchTogether(true), "The others have something else on their screens")
        XCTAssertEqual(film.otherFile, bob, "It plays all the same, and has times of its own")
        XCTAssertEqual(film.view([], size: .zero).sources, [])
        let question = try answer(film, stream: false, playing(own))
        XCTAssertEqual(question["together"] as? Bool, true)
        XCTAssertNil(film.otherFile)
        XCTAssertFalse(film.watchTogether(false))
        XCTAssertNil(try answer(film, stream: false, playing(own))["together"])
    }

    func testARefusalNamesTheSourceThatWouldPlayIfThereIsOne() throws {
        let film = try NativeFilm(file: UUID())
        let bob = UUID().uuidString.lowercased()
        func refused(_ offer: [String: Any]) throws -> String? {
            let data: [String: Any] = ["reasons": [Any](), "sources": [["file": bob, "name": "Uncle Bob"]]]
            _ = try film.request(nothing, at: 0)
            let body = try JSONSerialization.data(withJSONObject: ["status": "error", "error": "No", "data": data.merging(offer) { $1 }])
            guard case .unplayable = film.answered(NativeResponse(status: 422, body: body)) else { throw LocalMediaError.invalidResponse }
            return film.offer?.name
        }
        XCTAssertNil(try refused([:]))
        XCTAssertEqual(try refused(["offer": bob]), "Uncle Bob")
        XCTAssertNil(try refused(["offer": UUID().uuidString.lowercased()]), "Nobody can agree to what has no name")
    }

    func testAFilmTellsWhatPlaysAndWhatTheConnectionCarries() throws {
        let film = try NativeFilm(file: UUID())
        let choice: [String: Any] = ["qualities": ["original", "1080p", "720p"], "original": "4K HDR"]
        try answer(film, stream: false, choice.merging(["source": ["bit_rate": 62_000_000, "audio": [["index": 1]]]]) { $1 })
        XCTAssertNil(film.view([], size: .zero).scale?.connection)
        let loads = { (received: UInt64) in
            film.loads(FilmLoading(waiting: false, positionMs: 0, loadedMs: nil, received: received))
        }
        _ = loads(0)
        Thread.sleep(forTimeInterval: 0.1)
        _ = loads(1_000_000)
        XCTAssertNotNil(film.view([], size: .zero).scale?.connection)

        try answer(film, stream: true, choice.merging([
            "note": "Converted to 1080p", "details": [["label": "Picture", "value": "H.264 1080p"]],
            "video": ["codec": "h264", "width": 1920, "height": 804, "original": false, "hdr": false],
            "audio": [["track": 1, "name": "English", "codec": "aac", "channels": 6, "original": false, "about": "AAC 5.1"],
                      ["track": 2, "name": "German", "codec": "ac3", "channels": 2, "original": true, "about": "AC-3 stereo"]],
        ]) { $1 })
        let own = [track("1", title: "English"), track("2", title: "German", selected: true)]
        let view = film.view(own, size: CGSize(width: 1280, height: 536))
        XCTAssertEqual(film.start.note, "Converted to 1080p")
        XCTAssertEqual(view.details.map(\.value), ["H.264 1080p", "AC-3 stereo"])
        XCTAssertEqual(view.scale?.steps.map(\.name), ["720p", "1080p", "Original"])
        XCTAssertEqual(view.scale?.steps.map(\.plays), [true, false, false], "AVPlayer moves between them by itself")
        XCTAssertNotNil(view.scale?.connection, "The connection is still the same")
        film.moved()
        XCTAssertNil(film.view(own, size: .zero).scale?.connection)
    }

    func testCommentaryIsNeverChosenForTheViewer() throws {
        let commentary = FilmSubtitleChoice.track(2)
        let film = try film(subtitles: [["choice": ["track": 2], "language": "en", "commentary": true, "delivery": ["from": "player"]]])
        let account = PlaybackCookieTicket.Defaults(language: "en", region: nil, subtitleMode: "on")
        XCTAssertEqual(film.preferences(account, nothing, audio: [], own: [track("1")]).subtitles.map(\.playable), [false])
        XCTAssertFalse(film.choose(commentary))
        film.chose()
        let chosen = film.preferences(account, nothing, audio: [], own: [track("1")])
        XCTAssertEqual(chosen.subtitles.map(\.playable), [true])
        XCTAssertEqual(chosen.manualSubtitleId, "1")
    }
}
#endif
