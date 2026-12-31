#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
import UIKit
import XCTest
@testable import FerrexFoundation

/// The production owner plays what the server says, in the player it names, and goes on at the same place when that
/// stops. The answers are controlled; files and streams come from an authenticated origin on this device, and AVPlayer
/// and VLC really decode them. Simulator evidence only.
@MainActor
final class FilmPlaybackAcceptanceTests: XCTestCase {
    private static var pieces: [Data]?
    /// Eight pieces of four seconds.
    private func pieces() async throws -> [Data] {
        if let pieces = Self.pieces { return pieces }
        let made = try await AuthenticatedPlaybackFixture.pieces()
        Self.pieces = made
        return made
    }

    func testAStreamPlaysInPlaceOfTheFileUntilTheViewerLeaves() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let stream = server.origin.addStream(try await pieces())
        server.answers = [server.plays("avplayer", stream: stream)]
        try await server.play(from: 9)
        XCTAssertEqual(server.owner.playback.engine, .primary)
        XCTAssertEqual(server.owner.player.currentTime().seconds, 9, accuracy: 0.5)
        try await picture(of: server.owner, after: 9)
        XCTAssertEqual(server.questions.count, 1)
        XCTAssertEqual(server.questions[0]["position"] as? Double, 9)
        XCTAssertEqual(server.connection.tickets, 1)
        XCTAssertEqual(server.origin.snapshot().leakedAccountHeaders, 0)

        server.owner.stopPlayback()
        try await eventually("the server can end its work") { server.ended == [stream.session] }
    }

    func testTheServerNamesThePlayerAndTellsTheViewerWhenThereIsNone() async throws {
        let server = try await FilmServer(try await MatchedAudioFixture.load().mkv)
        defer { server.stop() }
        // By what this device knows of it, AVPlayer would play the file.
        server.answers = [server.plays("vlckit")]
        try await server.play()
        XCTAssertEqual(server.owner.playback.engine, .local)
        try await picture(of: server.owner)
        XCTAssertEqual(server.connection.tickets, 1)

        let sentence = "This device cannot play AC-4 sound"
        server.answers = [server.refuses(sentence)]
        do {
            try await server.play()
            XCTFail("A refused film played")
        } catch PlaybackTransportError.unsupported(let message) { XCTAssertEqual(message, sentence) }
        XCTAssertEqual(server.owner.playbackStop, .refused(sentence, again: false))
        XCTAssertEqual(server.connection.tickets, 1)

        // It may have time for the film later.
        server.answers = [server.refuses(sentence, busy: true)]
        do {
            try await server.play()
            XCTFail("A refused film played")
        } catch PlaybackTransportError.busy(let message) { XCTAssertEqual(message, sentence) }
        XCTAssertEqual(server.owner.playbackStop, .refused(sentence, again: true))
    }

    /// The phone leaves its Wi-Fi while the film is on its way, or in the middle of it.
    func testAFilmThatTakesMoreThanTheViewerAllowsStopsWithTheServersWords() async throws {
        let film = try await MatchedAudioFixture.load().mkv
        let sentence = "This film takes more than your data limit"
        for loading in [true, false] {
            let server = try await FilmServer(film, pace: loading ? film.count / 400 : nil)
            defer { server.stop() }
            let owner = server.owner
            owner.mobileDataLimit = { 1_500_000 }
            server.answers = [server.plays("vlckit"), server.refuses(sentence)]
            if loading {
                server.meanwhile = { owner.network.isExpensive = true }
                do {
                    try await server.play()
                    XCTFail("A film that may not play did")
                } catch PlaybackTransportError.unsupported(let message) { XCTAssertEqual(message, sentence) }
            } else {
                try await server.play()
                try await picture(of: owner)
                owner.network.isExpensive = true
                try await eventually("the film stops") { owner.playbackStop != nil }
            }
            XCTAssertEqual(owner.playbackStop, .refused(sentence, again: !loading))
            XCTAssertEqual(server.questions.map { $0["limit"] as? Int }, [nil, 1_500_000])
        }
    }

    func testAPlayerThatRefusesTheFileIsLeftOutOfTheNextAnswer() async throws {
        let server = try await FilmServer(try await MatchedAudioFixture.load().mkv)
        defer { server.stop() }
        server.answers = [server.plays("avplayer"), server.plays("vlckit")]
        try await server.play(from: 4)
        try await eventually("the other player goes on", seconds: 20) { server.owner.playback.engine == .local }
        try await picture(of: server.owner, after: 4)
        let failed = try XCTUnwrap(server.questions.last?["failed"] as? [[String: String]])
        XCTAssertEqual(failed.map { $0["player"] }, ["avplayer"])
        XCTAssertEqual(server.questions.last?["position"] as? Double, 4)
    }

    /// AVPlayer keeps silent about it: the sound plays, and the screen stays black.
    func testSoundWithoutAPictureLeadsToTheOtherPlayer() async throws {
        var bytes = try await AuthenticatedPlaybackFixture.movie(durationSeconds: 24, soundtrack: .stereoTones, codec: .hevc)
        let name = try XCTUnwrap(bytes.range(of: Data("hvc1".utf8)))
        bytes.replaceSubrange(name, with: Data("hev1".utf8))
        let server = try await FilmServer(bytes)
        defer { server.stop() }
        server.answers = [server.plays("avplayer"), server.plays("vlckit")]
        try await server.play()
        XCTAssertEqual(server.owner.playback.engine, .primary)
        try await eventually("the other player goes on", seconds: 20) { server.owner.playback.engine == .local }
        try await picture(of: server.owner)
        let failed = try XCTUnwrap(server.questions.last?["failed"] as? [[String: String]])
        XCTAssertEqual(failed.map { $0["part"] }, ["video"])
    }

    func testAFilmGoesOnWhereItsStreamEnded() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let first = server.origin.addStream(try await pieces(), stoppingAt: 4, .ended)
        let second = server.origin.addStream(try await pieces())
        server.answers = [server.plays("avplayer", stream: first), nil, server.plays("avplayer", stream: second)]
        try await server.play(from: 9)
        try await picture(of: server.owner, after: 9.2)
        server.origin.endStreams()
        try await eventually("the first stream is over", seconds: 20) { server.questions.count > 1 }
        XCTAssertEqual(try XCTUnwrap(server.questions[1]["position"] as? Double), 16, accuracy: 1)
        XCTAssertNil(server.questions[1]["failed"], "Nothing is wrong with how it played")
        try await eventually("asked again until there is an answer", seconds: 20) { server.questions.count == 3 }
        try await picture(of: server.owner, after: 16.5)
        XCTAssertNil(server.owner.playbackStop)
        XCTAssertLessThan(server.owner.player.currentTime().seconds, 24, "The film went on from another place")
        server.owner.seek(seconds: 27)
        try await picture(of: server.owner, after: 27)
    }

    /// While pieces fail AVPlayer does not begin with the ones it has, nor does
    /// it once it has them all.
    func testAFilmPlaysWhileItsServerIsAwayForAWhile() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let stream = server.origin.addStream(try await pieces(), stoppingAt: 4, .away(12))
        server.answers = [server.plays("avplayer", stream: stream)]
        try await server.play(from: 9)
        try await picture(of: server.owner, after: 9.2, within: 8)
        try await picture(of: server.owner, after: 16.5, within: 20)
        XCTAssertEqual(server.questions.count, 1, "The stream was still there")
        XCTAssertNil(server.owner.playbackStop)
    }

    /// For this AVPlayer waits for ever.
    func testAFilmOutlivesAServerThatFallsSilent() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        server.owner.primaryPatience = 2
        let first = server.origin.addStream(try await pieces(), stoppingAt: 4, .silent)
        let second = server.origin.addStream(try await pieces())
        server.answers = [server.plays("avplayer", stream: first), server.plays("avplayer", stream: second)]
        try await server.play(from: 13)
        try await eventually("asked again", seconds: 20) { server.questions.count == 2 }
        try await picture(of: server.owner, after: 16.5)
        XCTAssertNil(server.owner.playbackStop)
    }

    /// AVPlayer says that it has enough, and waits all the same for as long as more comes.
    func testAFilmBeginsWhenItComesHardlyFasterThanItPlays() async throws {
        let pieces = try await pieces()
        let second = pieces.dropFirst().map(\.count).reduce(0, +) / 32
        let server = try await FilmServer(Data("Nothing here opens this file".utf8), pace: second * 12 / 100)
        defer { server.stop() }
        server.answers = [server.plays("avplayer", stream: server.origin.addStream(pieces))]
        try await server.play()
        try await picture(of: server.owner, after: 6)
        XCTAssertEqual(server.questions.count, 1)
    }

    /// AVPlayer alone waits for most of a long piece, and for ever with a film that comes more slowly than it plays.
    func testAFilmBeginsWithAFewSecondsOfIt() async throws {
        let pieces = try await pieces()
        let tenth = pieces.dropFirst().map(\.count).reduce(0, +) / 320
        for (pace, seconds) in [(1.3, 9), (0.9, 14)] {
            let server = try await FilmServer(Data("Nothing here opens this file".utf8), pace: Int(Double(tenth) * pace))
            defer { server.stop() }
            server.answers = [server.plays("avplayer", stream: server.origin.addStream(pieces, joiningLast: 8))]
            let begun = ContinuousClock.now
            try await server.play()
            try await picture(of: server.owner, after: 1)
            XCTAssertLessThan(begun.duration(to: .now), .seconds(seconds), "\(pace) times as fast as it plays")
            XCTAssertEqual(server.questions.count, 1)
        }
    }

    /// The original comes half as fast as it plays, until the server is asked for less.
    func testAFilmComesInAStreamUntilTheConnectionCarriesItAgain() async throws {
        let film = try await AuthenticatedPlaybackFixture.movie(durationSeconds: 60)
        let second = film.count / 60
        // Its pictures are simple. An empty box makes it large enough to measure a connection by.
        let empty = Data(count: 4 << 20)
        let box = withUnsafeBytes(of: UInt32(empty.count + 8).bigEndian) { Data($0) } + Data("free".utf8)
        let server = try await FilmServer(film + box + empty, pace: second / 20)
        defer { server.stop() }
        let original = server.plays("avplayer", bitRate: second * 8)
        let pieces = try await AuthenticatedPlaybackFixture.pieces(durationSeconds: 60)
        let stream = server.plays("avplayer", stream: server.origin.addStream(pieces), bitRate: second * 8)
        server.answers = [original, stream, original]
        server.meanwhile = { server.meanwhile = { server.origin.pace(nil) } }
        try await server.play()
        let owner = server.owner
        try await eventually("less of the film", seconds: 20) { server.questions.count == 2 }
        let speed = try XCTUnwrap(server.questions[1]["connection"] as? Int)
        XCTAssertLessThan(speed, second * 8)
        XCTAssertGreaterThan(speed, second * 2)
        XCTAssertNil(server.questions[0]["connection"])
        try await picture(of: owner, after: 1)
        XCTAssertNotNil(owner.filmView())

        // It takes a while before the original is worth another try.
        try await eventually("the original again", seconds: 30) { server.questions.count == 3 }
        XCTAssertNil(server.questions[2]["connection"])
        let place = try XCTUnwrap(server.questions[2]["position"] as? Double)
        XCTAssertGreaterThan(place, 5)
        try await picture(of: owner, after: place + 1)
        XCTAssertNil(owner.playbackStop)
    }

    /// The server has another form of it before the first one is there.
    func testAFileThatOpensTooSlowlyComesInAStream() async throws {
        let film = try await MatchedAudioFixture.load().mkv
        let server = try await FilmServer(film, pace: film.count / 400)
        defer { server.stop() }
        server.answers = [server.plays("vlckit", bitRate: film.count),
                          server.plays("avplayer", stream: server.origin.addStream(try await pieces()))]
        server.meanwhile = { server.meanwhile = { server.origin.pace(nil) } }
        try await server.play(from: 5)
        try await eventually("less of the film", seconds: 20) { server.questions.count == 2 }
        XCTAssertNotNil(server.questions[1]["connection"])
        try await picture(of: server.owner, after: 5)
        XCTAssertEqual(server.owner.playback.engine, .primary)
        XCTAssertNil(server.owner.playbackStop)
    }

    /// AVPlayer does not list the last piece among those it has. The picture does not stand still for that.
    func testAFilmPlaysToTheEndOfALongLastPiece() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let stream = server.origin.addStream(try await pieces(), joiningLast: 3)
        server.answers = [server.plays("avplayer", stream: stream)]
        try await server.play(from: 18)
        // Without sound AVPlayer goes on only while its picture goes somewhere. In the app it always does.
        let screen = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        try XCTUnwrap(server.owner.player.currentItem).add(screen)
        try await eventually("the film ends", seconds: 25) { server.owner.playback.phase == .ended }
        XCTAssertEqual(server.questions.count, 1)
    }

    func testSubtitlesOfAStreamAppearAndStayAfterAJumpBack() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let stream = server.origin.addStream(try await pieces(), words: ["Dialogue"])
        server.answers = [server.plays("avplayer", stream: stream, subtitles: [server.inside("Dialogue", track: 2)])]
        try await server.play(from: 20)
        let owner = server.owner, words = try Words(of: owner)
        let tracks = try await owner.playbackTracks()
        XCTAssertEqual(tracks.subtitles.map(\.name), ["Dialogue"])
        try await owner.selectTrack(.subtitle(tracks.subtitles[0].id), generation: tracks.generation)
        try await eventually("its line is on the screen", seconds: 15) { words.last?.contains("Dialogue") == true }
        XCTAssertEqual(server.questions.count, 1, "The player had them")
        owner.seek(seconds: 9)
        try await eventually("the lines from before the choice", seconds: 15) { words.last == "Dialogue 2" }
    }

    func testSubtitlesThatTheAccountAsksForAppearByThemselvesAndStayAfterAJumpBack() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        server.origin.accountWants(["language": "en", "subtitle_mode": "on"])
        let stream = server.origin.addStream(try await pieces(), words: ["Commentary", "Dialogue"])
        server.answers = [server.plays("avplayer", stream: stream, subtitles: [
            server.inside("Commentary", track: 2).merging(["commentary": true]) { $1 }, server.inside("Dialogue", track: 3)
        ])]
        try await server.play(from: 20)
        let words = try Words(of: server.owner)
        try await eventually("a line of the film", seconds: 15) { words.last?.contains("Dialogue") == true }
        server.owner.seek(seconds: 9)
        try await eventually("the lines from before the start", seconds: 15) { words.last == "Dialogue 2" }
        XCTAssertFalse(words.all.contains { $0.contains("Commentary") })
        XCTAssertEqual(server.questions.count, 1)
    }

    /// The viewer jumps while the server looks for the subtitles they chose.
    func testAJumpMadeDuringAChangeOfStreamsCounts() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let subtitles: [[String: Any]] = [["choice": ["track": 3], "language": "en", "delivery": ["from": "server"]]]
        let without = server.origin.addStream(try await pieces()), with = server.origin.addStream(try await pieces())
        server.answers = [server.plays("avplayer", stream: without, subtitles: subtitles),
                          server.plays("avplayer", stream: with, subtitles: subtitles, drawn: ["track": 3])]
        try await server.play()
        let owner = server.owner
        try await picture(of: owner)
        let tracks = try await owner.playbackTracks()
        server.meanwhile = { owner.seek(seconds: 21) }
        try await owner.selectTrack(.subtitle(tracks.subtitles[0].id), generation: tracks.generation)
        XCTAssertLessThan(try XCTUnwrap(server.questions.last?["position"] as? Double), 10, "The jump came later")
        XCTAssertEqual(owner.player.currentTime().seconds, 21, accuracy: 1.5)
        try await picture(of: owner, after: 21)
    }

    func testSubtitlesFromAnotherStreamReplaceItOnlyOnceTheServerHasThem() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let subtitles: [[String: Any]] = [["choice": ["track": 3], "language": "en", "delivery": ["from": "server"]]]
        let without = server.origin.addStream(try await pieces()), with = server.origin.addStream(try await pieces())
        server.answers = [server.plays("avplayer", stream: without, subtitles: subtitles), NativeResponse(status: 503)]
        try await server.play()
        let owner = server.owner
        try await picture(of: owner)
        var tracks = try await owner.playbackTracks()
        XCTAssertEqual(tracks.subtitles.map(\.name), ["English"])
        let item = owner.player.currentItem
        do {
            try await owner.selectTrack(.subtitle(tracks.subtitles[0].id), generation: tracks.generation)
            XCTFail("A busy server drew subtitles")
        } catch LocalMediaError.unavailableTrack {}
        XCTAssertTrue(owner.player.currentItem === item, "The film did not play on")
        try await eventually("it still plays") { owner.playback.phase == .playing }

        server.answers = [server.plays("avplayer", stream: with, subtitles: subtitles, drawn: ["track": 3])]
        try await owner.selectTrack(.subtitle(tracks.subtitles[0].id), generation: tracks.generation)
        XCTAssertEqual(server.questions.last?["subtitle"] as? [String: Int], ["track": 3])
        try await picture(of: owner)
        tracks = try await owner.playbackTracks()
        XCTAssertEqual(tracks.subtitles.map(\.selected), [true])
    }

    func testAnotherQualityReplacesTheStreamOrTheViewerHearsThatThereIsNone() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let large = server.origin.addStream(try await pieces()), small = server.origin.addStream(try await pieces())
        let sentence = "This server does not convert videos"
        server.answers = [server.plays("avplayer", stream: large), NativeResponse(status: 503), server.refuses(sentence)]
        try await server.play(from: 5)
        let owner = server.owner
        try await picture(of: owner, after: 5)
        let item = owner.player.currentItem
        do {
            try await owner.chooseQuality(.p720)
            XCTFail("A busy server made a smaller picture")
        } catch LocalMediaError.unavailableTrack {}
        do {
            try await owner.chooseQuality(.p720)
            XCTFail("A server that converts nothing made a smaller picture")
        } catch LocalMediaError.refused(let message) { XCTAssertEqual(message, sentence) }
        XCTAssertTrue(owner.player.currentItem === item, "The film did not play on")

        server.answers = [server.plays("avplayer", stream: small)]
        try await owner.chooseQuality(.p720)
        XCTAssertFalse(owner.player.currentItem === item)
        try await picture(of: owner, after: 5)
        try await owner.chooseQuality(.p720) // It has that already.
        XCTAssertEqual(server.questions.dropFirst().map { $0["quality"] as? String }, ["720p", "720p", "720p"])
    }

    func testAQualityChosenWhileTheServerLooksForSubtitlesComesWithThem() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let subtitles: [[String: Any]] = [["choice": ["track": 3], "language": "en", "delivery": ["from": "server"]]]
        let without = server.origin.addStream(try await pieces()), late = server.origin.addStream(try await pieces())
        let both = server.origin.addStream(try await pieces())
        server.answers = [server.plays("avplayer", stream: without, subtitles: subtitles)]
            + [late, both].map { server.plays("avplayer", stream: $0, subtitles: subtitles, drawn: ["track": 3]) }
        try await server.play()
        let owner = server.owner
        try await picture(of: owner)
        let tracks = try await owner.playbackTracks()
        var quality: Task<Void, any Error>?
        server.meanwhile = { quality = Task { try await owner.chooseQuality(.p720) } }
        do {
            try await owner.selectTrack(.subtitle(tracks.subtitles[0].id), generation: tracks.generation)
            XCTFail("An answer from before the last choice counted")
        } catch PlaybackTransportError.staleAuthority {}
        try await XCTUnwrap(quality).value
        XCTAssertEqual(server.questions.count, 3)
        XCTAssertEqual(server.questions.last?["quality"] as? String, "720p")
        XCTAssertEqual(server.questions.last?["subtitle"] as? [String: Int], ["track": 3])
        try await picture(of: owner)
        let shown = try await owner.playbackTracks().subtitles
        XCTAssertEqual(shown.map(\.selected), [true])
    }

    /// Two files that play as they are have the same address. Only the server's list tells them apart.
    func testAnotherSourceReplacesTheFilmOnceItIsThereAndBeginsWhereItsCutDoes() async throws {
        let server = try await FilmServer(try await AuthenticatedPlaybackFixture.movie(durationSeconds: 40))
        defer { server.stop() }
        server.origin.opens(fromMS: 1_000, toMS: 9_000)
        server.answers = [server.plays("avplayer", sources: server.sources(playing: server.own))]
        try await server.play(from: 5)
        let owner = server.owner
        try await picture(of: owner, after: 5)
        XCTAssertEqual(owner.filmView()?.sources.map(\.name), ["This server", "Uncle Bob"])
        XCTAssertEqual(owner.filmView()?.sources.map(\.plays), [true, false])
        XCTAssertEqual(owner.episodeMarkers.map(\.kind), ["opening"])
        try await owner.chooseSource(server.own)
        XCTAssertEqual(server.questions.count, 1, "That one plays already")

        let item = owner.player.currentItem
        try await eventually("it plays") { owner.playback.phase == .playing }
        var playedOn = false
        server.meanwhile = { playedOn = owner.player.currentItem === item && owner.playback.phase == .playing }
        server.answers = [server.plays("avplayer", sources: server.sources(playing: server.bob), startsAt: 20)]
        try await owner.chooseSource(server.bob)
        XCTAssertTrue(playedOn, "The film did not play on until the answer")
        XCTAssertEqual(server.questions.last?["pick"] as? String, server.bob)
        XCTAssertLessThan(try XCTUnwrap(server.questions.last?["position"] as? Double), 15)
        XCTAssertFalse(owner.player.currentItem === item)
        XCTAssertEqual(owner.player.currentTime().seconds, 20, accuracy: 1.5)
        XCTAssertEqual(owner.otherFile, server.bob)
        XCTAssertTrue(owner.episodeMarkers.isEmpty, "That is a place in the other cut")
        try await picture(of: owner, after: 20)

        // The same cut from somewhere else goes on where the viewer is.
        server.answers = [server.plays("avplayer", sources: server.sources(playing: server.own))]
        try await owner.chooseSource(server.own)
        XCTAssertGreaterThan(owner.player.currentTime().seconds, 19)
        XCTAssertNil(owner.otherFile)
        XCTAssertEqual(owner.episodeMarkers.map(\.kind), ["opening"])
        try await picture(of: owner, after: 20)
    }

    func testASourceWithNothingToGiveLeavesTheFilmAsItIs() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let sentence = "Nothing comes from Uncle Bob right now. This server has another cut (1 h 57 min)."
        let stream = server.origin.addStream(try await pieces())
        let playing = server.plays("avplayer", stream: stream, sources: server.sources(playing: server.own))
        server.answers = [playing, NativeResponse(status: 503), server.refuses(sentence, offer: server.own),
                          server.plays("avplayer", stream: stream, sources: server.sources(playing: server.own, trouble: "Does not answer"))]
        try await server.play(from: 5)
        let owner = server.owner
        try await picture(of: owner, after: 5)
        let item = owner.player.currentItem
        do {
            try await owner.chooseSource(server.bob)
            XCTFail("A server that is away changed the source")
        } catch LocalMediaError.unavailableTrack {}
        do {
            try await owner.chooseSource(server.bob)
            XCTFail("A source without the film played it")
        } catch LocalMediaError.refused(let message) { XCTAssertEqual(message, sentence) }
        XCTAssertNil(owner.playback.offer, "Something plays")
        do {
            // The server found out itself, and has the film go on.
            try await owner.chooseSource(server.bob)
            XCTFail("Nobody heard that it plays from somewhere else")
        } catch LocalMediaError.unavailableTrack {}
        XCTAssertEqual(owner.filmView()?.sources.map(\.trouble), [nil, "Does not answer"])
        XCTAssertTrue(owner.player.currentItem === item, "The film did not play on")
        XCTAssertEqual(server.questions.dropFirst().map { $0["pick"] as? String }, [server.bob, server.bob, server.bob])
        server.answers = [playing]
        try await owner.chooseQuality(.p720)
        XCTAssertNil(server.questions.last?["pick"], "Nobody wants it any more")
        XCTAssertTrue(owner.player.currentItem === item)
    }

    func testASourceThatTheServerOffersPlaysOnceTheViewerAgrees() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let sentence = "The file on this server is not there. Uncle Bob has another cut (2 h 11 min)."
        server.answers = [server.refuses(sentence, offer: server.bob)]
        do {
            try await server.play(from: 9)
            XCTFail("Another cut played without a question")
        } catch PlaybackTransportError.unsupported(let message) { XCTAssertEqual(message, sentence) }
        let owner = server.owner
        XCTAssertEqual(owner.playbackStop, .refused(sentence, again: false))
        XCTAssertEqual(owner.playback.offer?.name, "Uncle Bob")

        server.answers = [server.plays("avplayer", stream: server.origin.addStream(try await pieces()),
                                       sources: server.sources(playing: server.bob), startsAt: 13)]
        try await server.play(from: 9, source: server.bob)
        XCTAssertNil(owner.playback.offer)
        XCTAssertEqual(server.questions.last?["pick"] as? String, server.bob)
        XCTAssertEqual(server.questions.last?["position"] as? Double, 9)
        XCTAssertEqual(owner.player.currentTime().seconds, 13, accuracy: 0.5)
        try await picture(of: owner, after: 13)
    }

    func testARoomGetsTheCutThatEverybodyHasAtTheSamePlace() async throws {
        let server = try await FilmServer(try await AuthenticatedPlaybackFixture.movie(durationSeconds: 40))
        defer { server.stop() }
        server.answers = [server.plays("avplayer", sources: server.sources(playing: server.bob))]
        try await server.play(from: 5)
        let owner = server.owner
        try await picture(of: owner, after: 5)
        XCTAssertNil(server.questions[0]["together"])
        XCTAssertEqual(owner.otherFile, server.bob)
        let item = owner.player.currentItem
        server.answers = [server.plays("avplayer", sources: server.sources(playing: server.own))]
        owner.watchTogether(true)
        try await eventually("the other cut", seconds: 10) {
            owner.otherFile == nil && owner.player.currentItem !== item && owner.playback.phase == .playing
        }
        XCTAssertEqual(server.questions.count, 2)
        XCTAssertEqual(server.questions[1]["together"] as? Bool, true)
        let place = try XCTUnwrap(server.questions[1]["position"] as? Double)
        XCTAssertGreaterThan(place, 5)
        try await picture(of: owner, after: place)
        XCTAssertLessThan(owner.player.currentTime().seconds, place + 8)
        owner.watchTogether(false)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(server.questions.count, 2, "What plays goes on")

        // The next film hears it from the start, and the one after it is nobody else's business.
        for together in [true, false] {
            try await server.play(from: 5, together: together)
            XCTAssertEqual(server.questions.last?["together"] as? Bool, together ? true : nil)
        }
    }

    func testASubtitleFileFromBesideTheFilmShowsInTheLocalPlayer() async throws {
        let server = try await FilmServer(try await MatchedAudioFixture.load().mkv)
        defer { server.stop() }
        let address = server.origin.addSubtitles("1\n00:00:00,000 --> 00:01:00,000\nGuten Abend\n", name: "film.de.srt")
        server.answers = [server.plays("vlckit", subtitles: [
            ["choice": ["file": "film.de.srt"], "language": "de", "delivery": ["from": "file", "address": address, "format": "srt"]]
        ])]
        try await server.play()
        let owner = server.owner
        try await picture(of: owner)
        let tracks = try await owner.playbackTracks()
        XCTAssertEqual(tracks.subtitles.map(\.name), ["German"])
        for choice in [tracks.subtitles[0].id, nil, tracks.subtitles[0].id] {
            try await owner.selectTrack(.subtitle(choice), generation: tracks.generation)
            // VLC changes over a moment later.
            var chosen: [Bool] = []
            for _ in 0..<50 where chosen != [choice != nil] {
                try await Task.sleep(for: .milliseconds(100))
                chosen = try await owner.playbackTracks().subtitles.map(\.selected)
            }
            XCTAssertEqual(chosen, [choice != nil], "The file appears once, and shows what is chosen")
        }
        XCTAssertEqual(server.questions.count, 1)
    }

    func testASubtitleFileThatComesAfterTheViewerSwitchedThemOffStaysOff() async throws {
        let server = try await FilmServer(try await MatchedAudioFixture.load().mkv)
        defer { server.stop() }
        server.origin.accountWants(["language": "de", "subtitle_mode": "on"])
        let address = server.origin.addSubtitles("1\n00:00:00,000 --> 00:01:00,000\nGuten Abend\n", name: "film.de.srt", late: true)
        server.answers = [server.plays("vlckit", subtitles: [
            ["choice": ["file": "film.de.srt"], "language": "de", "delivery": ["from": "file", "address": address, "format": "srt"]]
        ])]
        try await server.play()
        let owner = server.owner
        try await picture(of: owner)
        try await owner.selectTrack(.subtitle(nil), generation: owner.playbackTracks().generation)
        server.origin.sendSubtitles()
        try await Task.sleep(for: .seconds(2))
        let subtitles = try await owner.playbackTracks().subtitles
        XCTAssertEqual(subtitles.map(\.selected), [false])
        XCTAssertEqual(server.questions.count, 1)
    }

    /// The server could not be asked for new access before the old one ran out.
    func testAFilmGoesOnAfterItsAccessRanOut() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8), ticketLifetime: 6)
        defer { server.stop() }
        server.answers = [server.plays("avplayer", stream: server.origin.addStream(try await pieces()))]
        try await server.play(from: 5)
        try await picture(of: server.owner, after: 5)
        server.connection.unanswered["api/v1/stream/\(server.origin.mediaID.uuidString.lowercased())/ticket"] = 3
        try await eventually("the film is loaded again", seconds: 15) { server.questions.count > 1 }
        let place = try XCTUnwrap(server.questions[1]["position"] as? Double)
        XCTAssertGreaterThan(place, 6)
        try await picture(of: server.owner, after: place + 0.5)
        XCTAssertNil(server.owner.playbackStop)
        XCTAssertLessThan(server.owner.player.currentTime().seconds, place + 8, "The film went on from another place")
    }

    func testAnAnswerForAViewerWhoHasLeftIsGivenBack() async throws {
        let server = try await FilmServer(Data("Nothing here opens this file".utf8))
        defer { server.stop() }
        let stream = server.origin.addStream(try await pieces())
        server.answers = [server.plays("avplayer", stream: stream)]
        server.meanwhile = { server.owner.stopPlayback() }
        do {
            try await server.play()
            XCTFail("A film that was closed played")
        } catch PlaybackTransportError.staleAuthority {}
        try await eventually("the server can end its work") { server.ended == [stream.session] }
    }

    // MARK: Helpers

    /// A decoded picture from later than `seconds`, in whichever player is on.
    private func picture(of owner: NativeAuthorityOwner, after seconds: Double = 0, within limit: Double = 25) async throws {
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        var item: AVPlayerItem?
        defer { item?.remove(output) }
        try await eventually("a picture after \(seconds) s", seconds: limit) {
            if owner.playback.engine == .local {
                return Double(owner.playback.observation?.positionUS ?? 0) > seconds * 1_000_000 && (owner.localLatest?.displayedPictures ?? 0) > 0
            }
            if item !== owner.player.currentItem {
                item?.remove(output)
                item = owner.player.currentItem
                item?.add(output)
            }
            let time = owner.player.currentTime()
            return time.isNumeric && time.seconds > seconds && output.hasNewPixelBuffer(forItemTime: time)
        }
    }

    private func eventually(_ description: String, seconds: Double = 5, _ predicate: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(seconds))
        while ContinuousClock.now < deadline {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail(description)
        throw NativeRequestError.stale
    }
}

/// The lines on the screen, and the last of them.
private final class Words: NSObject, AVPlayerItemLegibleOutputPushDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private let output = AVPlayerItemLegibleOutput()
    private var lines: [String?] = []
    var all: [String] { lock.withLock { lines.compactMap { $0 } } }
    var last: String? { lock.withLock { lines.last ?? nil } }

    @MainActor
    init(of owner: NativeAuthorityOwner) throws {
        super.init()
        output.setDelegate(self, queue: .main)
        try XCTUnwrap(owner.player.currentItem).add(output)
    }

    func legibleOutput(_ output: AVPlayerItemLegibleOutput, didOutputAttributedStrings strings: [NSAttributedString],
                       nativeSampleBuffers: [Any], forItemTime itemTime: CMTime) {
        lock.withLock { lines.append(strings.first?.string) }
    }
}

/// A signed-in viewer, and what their server says about one film: one answer after the other, and the last one stays.
/// Nil is no answer at all.
@MainActor
private final class FilmServer {
    let origin: AuthenticatedPlaybackFixture
    let connection = HintConnection()
    let owner: NativeAuthorityOwner
    var answers: [NativeResponse?] = []
    /// What the viewer does while the next question is on its way.
    var meanwhile: (() -> Void)?
    private(set) var questions: [[String: Any]] = []
    private(set) var ended: [String] = []
    private let window: UIWindow

    /// `pace`: what each answer brings in a tenth of a second, in bytes.
    init(_ bytes: Data, ticketLifetime: Int = 300, pace: Int? = nil) async throws {
        origin = try AuthenticatedPlaybackFixture(bytes: bytes, renewsInPlace: true, ticketLifetime: ticketLifetime,
                                                  pacedPieceBytes: pace)
        owner = NativeAuthorityOwner(store: connection.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: connection, platformEvents: false)
        // VLC shows its pictures only in a window.
        window = UIWindow(windowScene: try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first))
        let controller = UIViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        owner.localSurface.frame = controller.view.bounds
        controller.view.addSubview(owner.localSurface)

        connection.playback = (origin, try await origin.start())
        let film = "api/v1/stream/\(origin.mediaID.uuidString.lowercased())/playback"
        connection.journalAnswer = { [unowned self] path, method, body in
            if path == film, method == "POST" {
                questions.append(try XCTUnwrap(try JSONSerialization.jsonObject(with: XCTUnwrap(body)) as? [String: Any]))
                if let act = meanwhile {
                    meanwhile = nil
                    act()
                }
                guard let answer = answers.count > 1 ? answers.removeFirst() : answers.first ?? nil else {
                    throw DirectConnectionHost.Failure.unavailable
                }
                return answer
            }
            guard path.hasPrefix(film + "/"), method == "DELETE" else { return nil }
            ended.append(String(path.dropFirst(film.count + 1)))
            return NativeResponse(status: 204)
        }
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !owner.canBrowse, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
    }

    func stop() {
        owner.stop()
        origin.stop()
        window.isHidden = true
    }

    func play(from seconds: UInt64 = 0, source: String? = nil, together: Bool = false) async throws {
        var request = NativePlaybackRequest(
            authority: try XCTUnwrap(owner.session.state.identity).authority, file: origin.mediaID, logical: UUID(), kind: .movie,
            title: "Fixture movie", startMS: seconds * 1000,
            facts: EngineFacts(fileExtension: "mp4", videoCodec: "h264", audioCodec: "aac", colorTransfer: nil,
                               localEngine: true, primaryRefused: false))
        request.source = source
        request.together = together
        try await owner.play(request)
    }

    /// `offer`: the source that would play if the viewer agreed.
    func refuses(_ sentence: String, busy: Bool = false, offer: String? = nil) -> NativeResponse {
        let reasons = busy ? [["kind": "server_busy"]] : []
        var data: [String: Any] = ["reasons": reasons]
        if let offer {
            data["offer"] = offer
            data["sources"] = sources(playing: nil)
        }
        return NativeResponse(status: 422, body: try! JSONSerialization.data(withJSONObject: [
            "status": "error", "error": sentence, "data": data]))
    }

    /// The film has two files: its own, and one that somebody shares.
    var own: String { origin.mediaID.uuidString.lowercased() }
    let bob = UUID().uuidString.lowercased()
    func sources(playing: String?, trouble: String? = nil) -> [[String: Any]] {
        var shared: [String: Any] = ["file": bob, "name": "Uncle Bob", "cut": "2 h 11 min", "about": "720p", "plays": playing == bob]
        shared["trouble"] = trouble
        return [["file": own, "name": "This server", "cut": "1 h 57 min", "about": "4K HDR", "plays": playing == own], shared]
    }

    /// English subtitles that the stream or the file brings.
    func inside(_ name: String, track: Int) -> [String: Any] {
        ["choice": ["track": track], "language": "en", "title": name, "delivery": ["from": "player", "name": name]]
    }

    /// The film in `player`: a stream made of it, or without one the file as it is, which takes so many bits a second.
    func plays(_ player: String, stream: (session: String, address: String)? = nil, subtitles: [[String: Any]] = [],
               drawn: [String: Any]? = nil, bitRate: Int? = nil, sources: [[String: Any]] = [], startsAt: Double? = nil) -> NativeResponse {
        var answer: [String: Any] = ["session": stream?.session ?? UUID().uuidString.lowercased(), "player": player,
                                     "method": stream == nil ? "original" : "video_converted", "subtitles": subtitles, "qualities": ["original"]]
        answer["stream"] = stream?.address
        answer["subtitle"] = drawn
        answer["source"] = bitRate.map { ["bit_rate": $0] }
        answer["sources"] = sources
        answer["starts_at"] = startsAt
        return NativeResponse(status: 200, body: try! JSONSerialization.data(withJSONObject: ["status": "success", "data": answer]))
    }
}
#endif
