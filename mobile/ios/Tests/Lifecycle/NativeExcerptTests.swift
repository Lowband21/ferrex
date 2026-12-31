#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
import UIKit
import XCTest
@testable import FerrexFoundation

/// Looking back at what has played: the pictures of the sitting and a few seconds once more. Both engines, the real
/// Rust lifecycle over the controlled account API, and an authenticated origin for each of two films.
@MainActor
final class NativeExcerptTests: XCTestCase {
    func testPicturesAreTheOnesOnTheScreenOfAVPlayer() async throws { try await checkPictures("mp4") }
    func testPicturesAreTheOnesOnTheScreenOfTheLocalDecoder() async throws { try await checkPictures("mkv") }

    /// The red of the test pattern says which picture it is: 7 more with every tenth of a second.
    private func checkPictures(_ name: String) async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 60))
        defer { origin.stop() }
        let (owner, _) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        try await owner.play(request(owner, origin, name, startMS: 0))
        XCTAssertEqual(owner.playback.engine, name == "mkv" ? .local : .primary)
        try await eventually("it plays", seconds: 20) { (owner.playback.observation?.positionUS ?? 0) > 500_000 }
        XCTAssertNil(owner.displayedFrame(), "nobody has asked for pictures")
        owner.watchesPictures = true

        var checked = 0
        try await eventually("pictures in their right place", seconds: 25) {
            guard let frame = owner.displayedFrame() else { return false }
            let expected = Int(frame.positionMS / 100 * 7) % 256
            // Near the ends of the scale one picture more or less is another color altogether.
            guard (75...180).contains(expected) else { return false }
            XCTAssertEqual(Double(self.red(of: frame)), Double(expected), accuracy: 45)
            XCTAssertEqual(frame.aspect, 16.0 / 9, accuracy: 0.02)
            checked += 1
            if checked == 1 { self.checkUpright(frame) }
            return checked >= 4
        }

        // The place is another one from the moment of the jump, and its picture is not there yet.
        owner.seek(seconds: 40)
        XCTAssertNil(owner.displayedFrame())
        try await eventually("pictures from the other place", seconds: 15) { (owner.displayedFrame()?.positionMS ?? 0) >= 39_000 }
        owner.applicationEvent(.backgrounded)
        XCTAssertNil(owner.displayedFrame(), "nobody sees the screen behind another app")
        owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0))
        try await eventually("pictures again in front", seconds: 15) { owner.displayedFrame() != nil }
        owner.watchesPictures = false
        XCTAssertNil(owner.displayedFrame())
        XCTAssertEqual(owner.player.currentItem?.outputs.count ?? 0, 0)
        owner.stopPlayback()
        XCTAssertNil(owner.local.engine.displayedPixels)
    }

    private func red(of frame: PlaybackFrame) -> Int {
        let points = frame.points(width: 16, height: 9)
        return stride(from: 0, to: points.count, by: 4).reduce(0) { $0 + Int(points[$1]) } / (points.count / 4)
    }

    /// Green grows from the top to the bottom.
    private func checkUpright(_ frame: PlaybackFrame) {
        guard let data = frame.picture(width: 160), let picture = UIImage(data: data)?.cgImage else {
            return XCTFail("no picture to show")
        }
        XCTAssertEqual(picture.width, 160)
        XCTAssertEqual(picture.height, 90)
        var pixels = [UInt8](repeating: 0, count: 160 * 90 * 4)
        pixels.withUnsafeMutableBytes { bytes in
            CGContext(data: bytes.baseAddress, width: 160, height: 90, bitsPerComponent: 8, bytesPerRow: 640,
                      space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)?
                .draw(picture, in: CGRect(x: 0, y: 0, width: 160, height: 90))
        }
        func green(_ row: Int) -> Int { (0..<160).reduce(0) { $0 + Int(pixels[(row * 160 + $1) * 4 + 1]) } / 160 }
        func distance(_ row: Int, _ line: Int) -> Int {
            let expected = (line + Int(frame.positionMS / 100) * 5) % 256
            let apart = abs(green(row) - expected)
            return min(apart, 256 - apart)
        }
        // Lines 20 and 150 of 180 differ by half the scale.
        XCTAssertLessThan(distance(10, 20), distance(10, 150))
        XCTAssertLessThan(distance(75, 150), distance(75, 20))
    }

    func testAnExcerptPlaysBesideAPausedFilmAndLeavesBothViewingsAlone() async throws {
        try await checkExcerpt("mp4")
    }

    func testAnExcerptOnTheLocalDecoderPlaysBesideAnother() async throws {
        try await checkExcerpt("mkv")
    }

    private func checkExcerpt(_ name: String) async throws {
        let (owner, fixture, played, origins) = try await endedAndPaused(name)
        defer { owner.stop(); origins.forEach { $0.stop() } }
        let engine: NativePlaybackEngine = name == "mkv" ? .local : .primary
        XCTAssertEqual(played.file, origins[0].mediaID)
        let held = try XCTUnwrap(owner.playback.observation?.positionUS)
        let writes = fixture.progressWrites.count, begins = fixture.begins.count
        XCTAssertEqual(begins, 2, "one viewing for each film")
        let item = owner.player.currentItem

        let excerpt = try owner.openExcerpt(of: played, fromMS: 5_000, lengthMS: 3_000)
        XCTAssertEqual(excerpt.phase, .opening)
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        try await eventually("the excerpt's engine", seconds: 15) { excerpt.engine != nil }
        XCTAssertEqual(excerpt.engine, engine)
        if let surface = excerpt.surface {
            surface.frame = host.bounds
            host.rootViewController?.view.addSubview(surface)
        }
        try await eventually("the excerpt plays", seconds: 20) { excerpt.phase == .playing }
        if engine == .primary {
            XCTAssertGreaterThanOrEqual(excerpt.player.currentTime().seconds, 4.9)
            XCTAssertLessThan(excerpt.player.currentTime().seconds, 8.2)
            XCTAssertFalse(excerpt.pictured, "no view has shown it")
            excerpt.primaryDisplayReady()
            XCTAssertTrue(excerpt.pictured)
        } else {
            try await eventually("its own picture", seconds: 5) { excerpt.pictured }
            let layer = try XCTUnwrap(excerpt.surface.flatMap { DisplayedPicture.layer(in: $0.layer) })
            let shown = try XCTUnwrap(DisplayedPicture(of: layer))
            try await eventually("a picture to look at") { shown.current != nil }
            // From the beginning of the film it would be darker by a third of the scale.
            let place = 5_000 + excerpt.elapsedMS
            XCTAssertEqual(Double(red(of: PlaybackFrame(positionMS: place, pixels: try XCTUnwrap(shown.current)))),
                           Double(place / 100 * 7 % 256), accuracy: 50)
        }
        let begun = excerpt.elapsedMS
        XCTAssertLessThan(begun, 1_500, "it begins with its first picture")
        excerpt.pause()
        excerpt.resume()
        try await eventually("a second tap at once is not lost", seconds: 5) { excerpt.elapsedMS > begun + 200 }
        excerpt.pause()
        let paused = excerpt.elapsedMS
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertLessThanOrEqual(excerpt.elapsedMS, paused + 150)
        excerpt.resume()
        let resumed = ContinuousClock.now
        try await eventually("the excerpt ends by itself", seconds: 8) { excerpt.phase == .ended }
        XCTAssertLessThan(resumed.duration(to: .now), .seconds(5), "nothing plays past its end")
        XCTAssertEqual(Double(excerpt.elapsedMS), 3_000, accuracy: 350)
        XCTAssertNil(excerpt.player.currentItem)

        XCTAssertEqual(owner.playback.phase, .paused)
        XCTAssertEqual(owner.playback.request?.file, origins[1].mediaID)
        XCTAssertTrue(owner.player.currentItem === item)
        XCTAssertEqual(Double(owner.playback.observation?.positionUS ?? 0), Double(held), accuracy: 100_000)
        await owner.progressWritten()
        XCTAssertEqual(fixture.progressWrites.count, writes, "looking back is no progress")
        XCTAssertEqual(fixture.begins.count, begins, "looking back is no viewing")
        XCTAssertEqual(origins[0].snapshot().foreignCookies, 0)
        XCTAssertEqual(origins[0].snapshot().leakedAccountHeaders, 0)

        owner.resume()
        try await eventually("the other film goes on from its place", seconds: 15) {
            (owner.playback.observation?.positionUS ?? 0) > held + 500_000
        }
        XCTAssertEqual(fixture.begins.count, begins)
    }

    func testTheFirstCommandToTheItemBesideItEndsAnExcerptAndNothingBringsItBack() async throws {
        let (owner, _, played, origins) = try await endedAndPaused("mp4")
        defer { owner.stop(); origins.forEach { $0.stop() } }
        let commands: [(String, () -> Void)] = [
            ("pause", { owner.pause() }),
            ("a jump", { owner.seek(seconds: 9) }),
            ("the background", { owner.applicationEvent(.backgrounded) }),
            ("play", { owner.resume() }),
            ("another excerpt", { _ = try? owner.openExcerpt(of: played, fromMS: 1_000, lengthMS: 1_000) }),
            ("a close", { owner.stopPlayback() })
        ]
        for (name, act) in commands {
            let excerpt = try owner.openExcerpt(of: played, fromMS: 5_000, lengthMS: 3_000)
            if name == "pause" { try await eventually("it plays", seconds: 20) { excerpt.phase == .playing } }
            act()
            XCTAssertEqual(excerpt.phase, .ended, name)
            XCTAssertNil(excerpt.player.currentItem, name)
            try await Task.sleep(for: .milliseconds(150))
            XCTAssertEqual(excerpt.phase, .ended, name)
            XCTAssertNil(excerpt.player.currentItem, "\(name): a late answer opened it")
            if name == "the background" { owner.applicationEvent(.resumed(sample: HostClock.sample(), sleptUS: 0)) }
            if name == "play" {
                XCTAssertThrowsError(try owner.openExcerpt(of: played, fromMS: 5_000, lengthMS: 1_000), "a film plays")
                owner.pause()
            }
        }
    }

    func testAnExcerptAfterTheLastFilmNeedsNoItemAndEndsWithTheSession() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let audio = CountingAudio()
        let (owner, fixture) = try await signedInOwner(origin, audio: audio)
        defer { owner.stop() }
        try await owner.play(request(owner, origin, "mp4", startMS: 14_500))
        try await eventually("it ends", seconds: 20) { owner.playback.phase == .ended }
        weak var gone: NativeExcerpt?
        weak var film: NativePlayedFilm?
        do {
            let played = try XCTUnwrap(owner.playedFilm)
            film = played
            owner.stopPlayback()
            XCTAssertFalse(audio.active, "the silence after a film belongs to other apps")
            let most = UInt64(Int64.max)
            for (start, length) in [(8_000, 0), (8_000, NativeExcerpt.longestMS + 1), (8_000, UInt64.max), (UInt64.max, 1),
                                    (UInt64.max - 100, 1_000), (most, 1_000), (most / 1_000, 1_000)] as [(UInt64, UInt64)] {
                XCTAssertThrowsError(try owner.openExcerpt(of: played, fromMS: start, lengthMS: length), "\(start) \(length)") {
                    XCTAssertEqual($0 as? LocalMediaError, .invalidRange)
                }
            }
            XCTAssertFalse(audio.active)
            let excerpt = try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500)
            gone = excerpt
            try await eventually("it plays without an item", seconds: 20) { excerpt.phase == .playing }
            XCTAssertTrue(audio.active)
            XCTAssertEqual(owner.playback.phase, .idle)
            XCTAssertNil(owner.playback.request)
            try await eventually("it ends", seconds: 10) { excerpt.phase == .ended }
            XCTAssertFalse(audio.active)
            await owner.progressWritten()
            XCTAssertEqual(fixture.begins.count, 1)

            let last = try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500)
            try await signIn(owner, as: "bob")
            XCTAssertEqual(last.phase, .ended)
            XCTAssertNil(owner.playedFilm)
            XCTAssertThrowsError(try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500), "another account")
        }
        try await eventually("nothing holds on to them") { gone == nil && film == nil }
    }

    /// The server begins to convert a film as soon as it is asked. It has to hear that nobody will see it.
    func testAReplayThatEndsBeforeTheServerAnswersLeavesNoWorkBehind() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        try await owner.play(request(owner, origin, "mp4", startMS: 14_500))
        try await eventually("it ends", seconds: 20) { owner.playback.phase == .ended }
        let played = try XCTUnwrap(owner.playedFilm)
        owner.stopPlayback()

        let film = "api/v1/stream/\(origin.mediaID.uuidString.lowercased())/playback"
        var asked: [String] = [], closed: [String] = []
        var meanwhile: (() -> Void)?
        var more: [String: Any] = [:]
        fixture.journalAnswer = { path, method, _ in
            if path == film, method == "POST" {
                let session = UUID().uuidString.lowercased()
                asked.append(session)
                meanwhile?()
                meanwhile = nil
                var answer: [String: Any] = ["session": session, "player": "avplayer", "method": "original", "subtitles": [Any](),
                                             "qualities": ["original"]]
                answer.merge(more) { $1 }
                return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": answer]))
            }
            guard path.hasPrefix(film + "/"), method == "DELETE" else { return nil }
            closed.append(String(path.dropFirst(film.count + 1)))
            return NativeResponse(status: 204)
        }
        let first = try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500)
        meanwhile = { first.stop() }
        try await eventually("the server hears that nobody watches") { asked.count == 1 && closed == asked }
        XCTAssertEqual(first.phase, .ended)
        XCTAssertNil(first.player.currentItem)

        // The next one is asked about after that, and plays.
        let second = try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500)
        try await eventually("it plays", seconds: 20) { second.phase == .playing }
        second.primaryDisplayReady()
        XCTAssertTrue(second.pictured)
        XCTAssertEqual(asked.count, 2)
        XCTAssertEqual(closed.count, 1)
        try await eventually("it ends", seconds: 10) { second.phase == .ended }
        XCTAssertFalse(second.pictured, "its still picture takes over")
        try await eventually("and is closed as well") { closed == asked }

        // Another file can have something else at this place, however often somebody asks.
        more = ["sources": [["file": UUID().uuidString.lowercased(), "name": "Uncle Bob", "plays": true] as [String: Any]]]
        for count in [3, 4] {
            let other = try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500)
            try await eventually("it is not shown") { other.phase == .failed }
            try await eventually("and is closed as well") { asked.count == count && closed == asked }
        }
        more = [:]
        let last = try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500)
        try await eventually("the file that played is there again", seconds: 20) { last.phase == .playing }
        last.stop()

        // One that ends before anything was asked never asks.
        try owner.openExcerpt(of: played, fromMS: 8_000, lengthMS: 1_500).stop()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(asked.count, 5)
    }

    // MARK: - Helpers

    /// The first film has played to its end, and the second one is paused near its beginning.
    private func endedAndPaused(_ name: String) async throws
        -> (NativeAuthorityOwner, HintConnection, NativePlayedFilm, [AuthenticatedPlaybackFixture]) {
        let first = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        let second = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 60))
        let (owner, fixture) = try await signedInOwner(first)
        fixture.others[second.mediaID] = (second, try await second.start())
        owner.progressCadenceUS = 60_000_000
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        try await owner.play(request(owner, first, name, startMS: 14_500))
        try await eventually("the first film ends", seconds: 25) { owner.playback.phase == .ended }
        let played = try XCTUnwrap(owner.playedFilm)
        owner.stopPlayback()
        XCTAssertTrue(owner.playedFilm === played, "closing the player does not forget it")
        try await owner.play(request(owner, second, name, startMS: 0))
        XCTAssertNil(owner.playedFilm, "it is up to who asked to keep it")
        try await eventually("the second film plays", seconds: 20) { (owner.playback.observation?.positionUS ?? 0) > 1_500_000 }
        owner.pause()
        // The local decoder says a little later where it came to rest.
        try await Task.sleep(for: .milliseconds(400))
        await owner.progressWritten()
        return (owner, fixture, played, [first, second])
    }

    private func request(_ owner: NativeAuthorityOwner, _ origin: AuthenticatedPlaybackFixture, _ name: String,
                         startMS: UInt64) throws -> NativePlaybackRequest {
        NativePlaybackRequest(authority: try XCTUnwrap(owner.session.state.identity).authority, file: origin.mediaID,
                              logical: UUID(), kind: .episode, title: "Fixture", startMS: startMS,
                              facts: EngineFacts(fileExtension: name, videoCodec: "h264", audioCodec: nil, colorTransfer: nil,
                                                 localEngine: true, primaryRefused: false))
    }

    private func signedInOwner(_ origin: AuthenticatedPlaybackFixture, audio: any NativeAudioSessionPort = SystemAudioSession())
        async throws -> (NativeAuthorityOwner, HintConnection) {
        let fixture = HintConnection()
        fixture.playback = (origin, try await origin.start())
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, audioSession: audio)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await signIn(owner, as: "alice")
        return (owner, fixture)
    }

    private func signIn(_ owner: NativeAuthorityOwner, as user: String) async throws {
        try await owner.login(username: user, password: "fixture")
        try await eventually("signed in") { owner.session.state.identity != nil && owner.canBrowse }
    }

    private func window(containing view: UIView) throws -> UIWindow {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let controller = UIViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        view.frame = controller.view.bounds
        controller.view.addSubview(view)
        return window
    }

    private func eventually(_ description: String, seconds: Double = 5, _ predicate: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .milliseconds(Int(seconds * 1000)))
        while ContinuousClock.now < deadline {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(predicate(), description)
        guard predicate() else { throw NativeRequestError.stale }
    }
}

@MainActor
private final class CountingAudio: NativeAudioSessionPort {
    private(set) var active = false
    var output: AudioOutput { AudioOutput(present: true, volumeZero: false) }
    func activatePlayback() throws { active = true }
    func deactivate() { active = false }
}
#endif
