import AVFoundation
import Foundation
import XCTest
import FerrexFoundation
@testable import FerrexClient

/// Exercise the actual AVFoundation resource loader, including MP4 probing,
/// byte delivery, play/pause and the automatic return from a finished reel.
@MainActor
final class StoryDecoderTests: XCTestCase {
    func testReplayOverlayNeedsThreeSecondsOfPlaybackAfterBufferingOrInteraction() {
        let overlay = StoryReplayOverlay()
        let start = ContinuousClock.now
        func shown() -> Bool { overlay.shown(paused: false, assisted: false) }
        XCTAssertTrue(shown())
        overlay.update(playing: true, at: start)
        overlay.update(playing: false, at: start + .seconds(2))
        overlay.update(playing: true, at: start + .seconds(10))
        XCTAssertTrue(shown())
        overlay.update(playing: true, at: start + .seconds(12))
        overlay.show()
        overlay.update(playing: true, at: start + .seconds(13))
        overlay.update(playing: true, at: start + .seconds(15))
        XCTAssertTrue(shown())
        overlay.update(playing: true, at: start + .seconds(16))
        XCTAssertFalse(shown())
        XCTAssertTrue(overlay.shown(paused: true, assisted: false))
        XCTAssertTrue(overlay.shown(paused: false, assisted: true))

        // Replacing the decoder for the next window isn't a tap.
        overlay.update(playing: false, at: start + .seconds(17))
        XCTAssertFalse(shown())
        overlay.update(playing: true, at: start + .seconds(18))
        XCTAssertFalse(shown())
        overlay.show()
        XCTAssertTrue(shown())
    }

    func testReelPlaysThroughThePrivateLoaderAndReturnsOnceAtTheBound() async throws {
        let movie = try await makeMovie()
        let owner = StoryTestOwner()
        owner.allowAudio = true
        owner.captions = "fra"
        owner.audio = "pt_BR"
        let reel = UUID()
        let earlier = StoryBinding(file_id: UUID(), revision: "earlier")
        var copies = 0
        var delivered = 0
        var offsets = [Int]()
        let connection = StoryConnection(canManage: true, requireCurrent: {}, send: { request in
            switch request.path {
            case "api/v1/story/source/\(owner.file.uuidString.lowercased())":
                let body = #"{"status":"success","data":{"file_id":"\#(owner.file)","revision":"r","enabled":true,"can_manage":true}}"#
                return NativeResponse(status: 200, body: Data(body.utf8))
            case "api/v1/story/edits":
                return NativeResponse(status: 200, body: Data(#"{"status":"success","data":{"edits":[]}}"#.utf8))
            case "api/v1/story/edits/from-replay/\(reel.uuidString.lowercased())":
                XCTAssertEqual(request.method, .get)
                XCTAssertNil(request.body)
                copies += 1
                if copies > 1 { return NativeResponse(status: 410) }
                let draft = StoryLocalCut(sources: [earlier], instructions: .init(
                    scenes: [.init(source: 0, start_ms: 123_000, end_ms: 126_000)], order: [0], links: []))
                let json = String(decoding: try JSONEncoder().encode(draft), as: UTF8.self)
                return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(json)}"#.utf8))
            case "api/v1/story/preview":
                guard case .json(let payload) = request.body else { throw NativeRequestError.invalidPath }
                let fields = try JSONSerialization.jsonObject(with: payload) as? [String: Any]
                XCTAssertEqual(fields?["position_ms"] as? Int, 54_321)
                XCTAssertEqual(fields?["query"] as? String, "the lighthouse")
                XCTAssertEqual(fields?["language"] as? String, "fra")
                XCTAssertEqual(fields?["audio_language"] as? String, "pt-BR")
                let offset = try XCTUnwrap(fields?["offset"] as? Int)
                offsets.append(offset)
                let body = """
                {"status":"success","data":{"reel":{"id":"\(reel)","bytes":\(movie.count),"duration_ms":3000,"clips":1,"next_offset":\(offset + 3),
                 "moments":[{"until_ms":3000,"source_ms":123000,"season":1,"episode":2}]}}}
                """
                return NativeResponse(status: 200, body: Data(body.utf8))
            case "api/v1/story/reels/\(reel.uuidString.lowercased())":
                let range = try XCTUnwrap(request.headers["Range"])
                let bounds = range.dropFirst("bytes=".count).split(separator: "-")
                guard range.hasPrefix("bytes="), bounds.count == 2,
                      let first = Int(bounds[0]), let last = Int(bounds[1]),
                      first >= 0, last < movie.count, first <= last, last - first < 512 * 1024 else {
                    throw NativeRequestError.invalidPath
                }
                let bytes = movie.subdata(in: first..<(last + 1))
                if bytes.count > 1 { delivered += bytes.count }
                return NativeResponse(status: 206, headers: [
                    "Content-Type": "video/mp4", "Content-Length": "\(bytes.count)",
                    "Content-Range": "bytes \(first)-\(last)/\(movie.count)",
                ], body: bytes)
            default:
                XCTFail("Private replay must not call ordinary playback or history")
                throw NativeRequestError.invalidPath
            }
        })
        let story = StoryController(owner: owner)
        defer { story.retire() }
        story.follow(file: owner.file, connection: connection)
        try await playerEventually { story.source != nil }
        story.present()
        try await playerEventually { story.showing && !story.busy }
        XCTAssertFalse(story.canAddLastReplay)
        story.query = "the lighthouse"
        story.preview(.thread)
        try await playerEventually("The reel never started", seconds: 12) {
            (story.engine?.currentTime().seconds ?? 0) > 0.1
        }
        XCTAssertGreaterThan(delivered, 1)
        XCTAssertEqual(story.origin?.label, "S1 E2 · 02:03")
        let engine = try XCTUnwrap(story.engine)
        XCTAssertNil(story.captionsEnabled)
        story.toggleCaptions()
        XCTAssertNil(story.captionsEnabled, "A text-free MP4 cannot change the ordinary selection")
        let overlay = try XCTUnwrap(story.replayOverlay)
        let now = ContinuousClock.now
        overlay.update(playing: true, at: now)
        overlay.update(playing: true, at: now + .seconds(3))
        XCTAssertFalse(overlay.shown(paused: story.paused, assisted: false))
        story.toggle()
        XCTAssertTrue(story.paused)
        XCTAssertEqual(engine.rate, 0)
        story.toggle()
        XCTAssertFalse(story.paused)
        XCTAssertTrue(overlay.shown(paused: story.paused, assisted: false))
        try await playerEventually("The reel did not return", seconds: 10) { !story.showing }
        XCTAssertNil(engine.currentItem)
        XCTAssertNil(story.engine)
        XCTAssertNil(story.replayOverlay)
        XCTAssertNil(story.origin)
        XCTAssertEqual(owner.returned, [true])
        owner.positionMS = 76_000
        owner.captions = "en"
        owner.audio = nil
        story.present()
        try await playerEventually { story.showing && !story.busy }
        XCTAssertTrue(story.canAddLastReplay)
        story.listEdits()
        try await playerEventually { story.edits != nil }
        story.compose()
        story.addLastReplay()
        try await playerEventually { !story.busy }
        XCTAssertEqual(story.draft.additional, [earlier])
        let copied = story.draft.scenes
        XCTAssertEqual(copied, [.init(source: 1, start_ms: 123_000, end_ms: 126_000)])
        story.addLastReplay()
        try await playerEventually { !story.busy }
        XCTAssertEqual(copies, 2)
        XCTAssertEqual(story.draft.scenes, copied)
        XCTAssertEqual(story.draft.additional, [earlier])
        XCTAssertFalse(story.canAddLastReplay)
        story.closeEditor()
        story.hideEdits()
        let offset = try XCTUnwrap(story.more)
        story.preview(.thread, offset: offset)
        try await playerEventually { offsets.count == 2 && !story.busy }
        XCTAssertEqual(offsets, [0, 3])
        let stale = try XCTUnwrap(story.more)
        story.leave()
        owner.positionMS = 12_000
        story.present()
        try await playerEventually { story.showing && !story.busy }
        XCTAssertNil(story.more)
        story.preview(.thread, offset: stale)
        XCTAssertFalse(story.busy)
        XCTAssertEqual(offsets, [0, 3])
    }

    func testPauseShortcutsAndConfirmedRecapsPlayPrivatelyWithoutSeedingAnEdit() async throws {
        let movie = try await makeMovie()
        let flows = [(StoryPauseFixture.silent, StoryMode.recent),
                     (StoryPauseFixture.partial, StoryMode.recap),
                     (StoryPauseFixture.movie, StoryMode.movieSoFar)]
        for (context, expected) in flows {
            let server = StoryPauseFixture()
            server.movieBytes = movie
            server.response = context
            server.owner.allowAudio = true
            let story = try await server.follow()
            defer { story.retire() }
            if expected == .recent {
                story.present()
                try await playerEventually { story.context != nil && !story.busy }
                story.preview(.recent)
            } else {
                XCTAssertTrue(story.presentCatchUp(file: server.owner.file, at: server.owner.positionMS))
                try await playerEventually { story.confirmation != nil }
                XCTAssertTrue(server.previews.isEmpty)
                story.confirm(try XCTUnwrap(story.confirmation))
            }
            try await playerEventually("The protected replay never started", seconds: 12) {
                (story.engine?.currentTime().seconds ?? 0) > 0.2
            }
            XCTAssertEqual(server.previews.count, 1)
            XCTAssertEqual(server.previews.first?["mode"] as? String, expected.rawValue)
            story.leave()
            XCTAssertNil(story.engine)
            XCTAssertNil(story.context)
            XCTAssertFalse(story.canAddLastReplay)
            XCTAssertEqual(server.owner.returned, [true])
            XCTAssertEqual(server.reports, 0)
            XCTAssertEqual(server.writes, 0)
        }
    }

    func testPartyDecoderParksUntilReadyAndCannotRunPastTheServerClock() async throws {
        let server = StoryPartyServer()
        server.owner.allowAudio = true
        server.movie = try await makeMovie()
        server.phase = .loading
        server.autoStart = false
        let story = try await server.present()
        defer { story.retire() }
        story.join(.callback)
        try await playerEventually("The parked decoder never became ready", seconds: 12) {
            server.actions.filter { $0 == "ready" }.count >= 2
        }
        let engine = try XCTUnwrap(story.engine)
        XCTAssertEqual(engine.status, .readyToPlay)
        XCTAssertEqual(engine.rate, 0)
        let overlay = try XCTUnwrap(story.replayOverlay)
        XCTAssertTrue(overlay.shown(paused: story.paused, assisted: false))
        story.toggle()
        XCTAssertEqual(engine.rate, 0)
        server.autoStart = true
        try await playerEventually { server.phase == .playing }
        let votesAtStart = server.actions.filter { $0 == "ready" }.count
        XCTAssertGreaterThanOrEqual(votesAtStart, 3)
        server.now = server.start
        try await playerEventually { engine.currentTime().seconds > 0.05 }
        XCTAssertFalse(story.paused)
        server.now = server.start + 3_000_000
        try await playerEventually { !story.showing && server.actions.last == "leave" }
        XCTAssertNil(engine.currentItem)
        XCTAssertFalse(story.canAddLastReplay)
        XCTAssertEqual(server.owner.returned, [false])
        XCTAssertEqual(server.actions.filter { $0 == "ready" }.count, votesAtStart)
    }

    func testExchangeSelectsItsOwnCaptionsBeforePlayAndReturnsWithoutChangingTheFilm() async throws {
        let data = ExchangeFixture()
        data.owner.allowAudio = true
        data.owner.audio = "fr_FR"
        data.movie = try XCTUnwrap(Data(base64Encoded: Self.captionedMovie, options: .ignoreUnknownCharacters))
        let story = try await data.follow()
        defer { story.retire() }
        data.played(story)
        XCTAssertTrue(story.replayExchange())
        try await playerEventually("The captioned replay did not start", seconds: 12) {
            (story.engine?.currentTime().seconds ?? 0) > 0.05
        }
        story.toggle()
        let engine = try XCTUnwrap(story.engine)
        let item = try XCTUnwrap(engine.currentItem)
        let legible = try await item.asset.loadMediaSelectionGroup(for: .legible)
        let group = try XCTUnwrap(legible)
        let chosen = try XCTUnwrap(item.currentMediaSelection.selectedMediaOption(in: group))
        XCTAssertTrue(chosen.isPlayable)
        XCTAssertEqual(data.requests.first?["language"] as? String, "fr-FR")
        XCTAssertEqual(data.requests.first?["audio_language"] as? String, "fr-FR")
        XCTAssertNil(data.owner.captions)
        XCTAssertTrue(data.owner.returned.isEmpty)
        if group.allowsEmptySelection {
            XCTAssertEqual(story.captionsEnabled, true)
            story.toggleCaptions()
            XCTAssertEqual(story.captionsEnabled, false)
        }
        story.toggle()
        try await playerEventually("The exchange did not release its hold", seconds: 10) { !story.showing }
        XCTAssertNil(engine.currentItem)
        XCTAssertNil(story.captionsEnabled)
        XCTAssertNil(data.owner.captions)
        XCTAssertEqual(data.owner.audio, "fr_FR")
        XCTAssertEqual(data.owner.returned, [true])
        XCTAssertFalse(story.canAddLastReplay)
        XCTAssertEqual(data.reports, 0)
    }

    // A three-second silent navy frame with one French mov_text subtitle.
    // Recreate entirely from synthetic inputs with FFmpeg
    // printf '1\n00:00:00,000 --> 00:00:02,850\nLe phare est allumé.\n\n' | \
    // ffmpeg -f lavfi -i color=c=navy:s=160x90:r=4:d=3 -f srt -i pipe:0 -map 0:v -map 1:s \
    //     -c:v libx264 -pix_fmt yuv420p -c:s mov_text -metadata:s:s:0 language=fra \
    //     -disposition:s:0 0 -movflags +faststart -an -t 3 sample.mp4
    private static let captionedMovie = """
    AAAAIGZ0eXBpc29tAAACAGlzb21pc28yYXZjMW1wNDEAAAXHbW9vdgAAAGxtdmhkAAAAAAAAAAAAAAAAAAAD6AAAC7gAAQAA
    AQAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
    AAAAAwAAAv10cmFrAAAAXHRraGQAAAADAAAAAAAAAAAAAAABAAAAAAAAC7gAAAAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAA
    AAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAKAAAABaAAAAAAAkZWR0cwAAABxlbHN0AAAAAAAAAAEAAAu4AAAgAAABAAAAAAJ1
    bWRpYQAAACBtZGhkAAAAAAAAAAAAAAAAAABAAAAAwABVxAAAAAAALWhkbHIAAAAAAAAAAHZpZGUAAAAAAAAAAAAAAABWaWRl
    b0hhbmRsZXIAAAACIG1pbmYAAAAUdm1oZAAAAAEAAAAAAAAAAAAAACRkaW5mAAAAHGRyZWYAAAAAAAAAAQAAAAx1cmwgAAAA
    AQAAAeBzdGJsAAAAwHN0c2QAAAAAAAAAAQAAALBhdmMxAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAKAAWgBIAAAASAAAAAAA
    AAABFUxhdmM2Mi4yOC4xMDAgbGlieDI2NAAAAAAAAAAAAAAAGP//AAAANmF2Y0MBZAAK/+EAGWdkAAqs2UKN+TARAAADAAEA
    AAMACA8SJZYBAAZo6+PLIsD9+PgAAAAAEHBhc3AAAAABAAAAAQAAABRidHJ0AAAAAAAACWIAAAAAAAAAGHN0dHMAAAAAAAAA
    AQAAAAwAABAAAAAAFHN0c3MAAAAAAAAAAQAAAAEAAABoY3R0cwAAAAAAAAALAAAAAQAAIAAAAAABAABQAAAAAAEAACAAAAAA
    AQAAAAAAAAABAAAQAAAAAAEAAFAAAAAAAQAAIAAAAAABAAAAAAAAAAEAABAAAAAAAQAAQAAAAAACAAAQAAAAAChzdHNjAAAA
    AAAAAAIAAAABAAAAAwAAAAEAAAACAAAACQAAAAEAAABEc3RzegAAAAAAAAAAAAAADAAAAt0AAAAQAAAADQAAAA0AAAANAAAA
    FgAAAA8AAAANAAAADQAAABYAAAAPAAAADQAAABhzdGNvAAAAAAAAAAIAAAX3AAAJCAAAAfR0cmFrAAAAXHRraGQAAAADAAAA
    AAAAAAAAAAACAAAAAAAACyIAAAAAAAAAAAAAAAMAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAAAA
    AAAAAAAAAAAkZWR0cwAAABxlbHN0AAAAAAAAAAEAAAsiAAAAAAABAAAAAAFsbWRpYQAAACBtZGhkAAAAAAAAAAAAAAAAAA9C
    QAArfNAaQQAAAAAAMGhkbHIAAAAAAAAAAHNidGwAAAAAAAAAAAAAAABTdWJ0aXRsZUhhbmRsZXIAAAABFG1pbmYAAAAMbm1o
    ZAAAAAAAAAAkZGluZgAAABxkcmVmAAAAAAAAAAEAAAAMdXJsIAAAAAEAAADcc3RibAAAAGRzdHNkAAAAAAAAAAEAAABUdHgz
    ZwAAAAAAAAABAAAAAAH/AAAA/wAAAAAAAAAAAAAAAAABABD/////AAAAEmZ0YWIAAQABBUFyaWFsAAAAFGJ0cnQAAAAAAAAA
    RgAAAEYAAAAgc3R0cwAAAAAAAAACAAAAAQArfNAAAAABAAAAAAAAABxzdHNjAAAAAAAAAAEAAAABAAAAAQAAAAEAAAAcc3Rz
    egAAAAAAAAAAAAAAAgAAABcAAAACAAAAGHN0Y28AAAAAAAAAAgAACPEAAAmTAAAAYnVkdGEAAABabWV0YQAAAAAAAAAhaGRs
    cgAAAAAAAAAAbWRpcmFwcGwAAAAAAAAAAAAAAAAtaWxzdAAAACWpdG9vAAAAHWRhdGEAAAABAAAAAExhdmY2Mi4xMi4xMDAA
    AAAIZnJlZQAAA6ZtZGF0AAACnwYF//+b3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3JlIDE2NCAtIEguMjY0L01QRUctNCBB
    VkMgY29kZWMgLSBDb3B5bGVmdCAyMDAzLTIwMjUgLSBodHRwOi8vd3d3LnZpZGVvbGFuLm9yZy94MjY0Lmh0bWwgLSBvcHRp
    b25zOiBjYWJhYz0xIHJlZj0zIGRlYmxvY2s9MTowOjAgYW5hbHlzZT0weDM6MHgxMTMgbWU9aGV4IHN1Ym1lPTcgcHN5PTEg
    cHN5X3JkPTEuMDA6MC4wMCBtaXhlZF9yZWY9MSBtZV9yYW5nZT0xNiBjaHJvbWFfbWU9MSB0cmVsbGlzPTEgOHg4ZGN0PTEg
    Y3FtPTAgZGVhZHpvbmU9MjEsMTEgZmFzdF9wc2tpcD0xIGNocm9tYV9xcF9vZmZzZXQ9LTIgdGhyZWFkcz0zIGxvb2thaGVh
    ZF90aHJlYWRzPTEgc2xpY2VkX3RocmVhZHM9MCBucj0wIGRlY2ltYXRlPTEgaW50ZXJsYWNlZD0wIGJsdXJheV9jb21wYXQ9
    MCBjb25zdHJhaW5lZF9pbnRyYT0wIGJmcmFtZXM9MyBiX3B5cmFtaWQ9MiBiX2FkYXB0PTEgYl9iaWFzPTAgZGlyZWN0PTEg
    d2VpZ2h0Yj0xIG9wZW5fZ29wPTAgd2VpZ2h0cD0yIGtleWludD0yNTAga2V5aW50X21pbj00IHNjZW5lY3V0PTQwIGludHJh
    X3JlZnJlc2g9MCByY19sb29rYWhlYWQ9NDAgcmM9Y3JmIG1idHJlZT0xIGNyZj0yMy4wIHFjb21wPTAuNjAgcXBtaW49MCBx
    cG1heD02OSBxcHN0ZXA9NCBpcF9yYXRpbz0xLjQwIGFxPTE6MS4wMACAAAAANmWIhAAU//7s2n4FNzAOOfOaEvIdK3K6mnpi
    Z2Lm+kpHAGFe1MsA1gfApo6nubIEjAAQIDZx4QAAAAxBmiRsQT/+tSqAHjAAAAAJQZ5CeII/ABFxABVMZSBwaGFyZSBlc3Qg
    YWxsdW3DqS4AAAAJAZ5hdEEPACDgAAAACQGeY2pBDwAg4QAAABJBmmhJqEFomUwIJf/+tSqAHjEAAAALQZ6GRREsEf8AEXEA
    AAAJAZ6ldEEPACDhAAAACQGep2pBDwAg4AAAABJBmqtJqEFsmUwIIf/+qlUAPGAAAAALQZ7JRRUsEf8AEXEAAAAJAZ7qakEP
    ACDgAAA=
    """

    func testExchangeWithMissingCaptionTrackOffersRewindBeforeAnyPlayback() async throws {
        let data = ExchangeFixture()
        data.owner.allowAudio = true
        data.movie = try await makeMovie()
        let story = try await data.follow()
        defer { story.retire() }
        data.played(story)
        XCTAssertTrue(story.replayExchange())
        try await playerEventually("A captionless MP4 was accepted", seconds: 12) { !story.busy }
        XCTAssertTrue(story.showing)
        XCTAssertNil(story.engine)
        XCTAssertTrue(story.exchangeRetry)
        XCTAssertNotNil(story.notice)
        XCTAssertTrue(data.owner.returned.isEmpty)
        story.leave()
        XCTAssertEqual(data.owner.returned, [true])
        XCTAssertEqual(data.reports, 0)
    }

    private func makeMovie() async throws -> Data {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".mp4")
        defer { try? FileManager.default.removeItem(at: url) }
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = true
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 320, AVVideoHeightKey: 180,
        ])
        let frames = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: 320, kCVPixelBufferHeightKey as String: 180,
        ])
        guard writer.canAdd(input) else { throw NativeRequestError.undecodable }
        writer.add(input)
        guard writer.startWriting() else { throw NativeRequestError.undecodable }
        writer.startSession(atSourceTime: .zero)
        let pool = try XCTUnwrap(frames.pixelBufferPool)
        for frame in 0..<30 {
            try await playerEventually { input.isReadyForMoreMediaData }
            var image: CVPixelBuffer?
            let result = CVPixelBufferPoolCreatePixelBuffer(nil, pool, &image)
            guard result == kCVReturnSuccess, let image else { throw NativeRequestError.undecodable }
            CVPixelBufferLockBaseAddress(image, [])
            let bytes = try XCTUnwrap(CVPixelBufferGetBaseAddress(image))
            memset(bytes, Int32(frame * 7), CVPixelBufferGetBytesPerRow(image) * 180)
            CVPixelBufferUnlockBaseAddress(image, [])
            guard frames.append(image, withPresentationTime: CMTime(value: Int64(frame), timescale: 10)) else {
                throw NativeRequestError.undecodable
            }
        }
        input.markAsFinished()
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            writer.finishWriting { done.resume() }
        }
        guard writer.status == .completed else { throw NativeRequestError.undecodable }
        return try Data(contentsOf: url)
    }
}
