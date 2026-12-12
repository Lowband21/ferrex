#if os(iOS)
import Foundation
import XCTest
import UIKit
import AVFoundation
import FerrexPresentationCore
@testable import FerrexFoundation

@MainActor
final class LocalPlaybackAcceptanceTests: XCTestCase {
    private final class FileBytes: MediaByteSource, @unchecked Sendable {
        private let lock = NSLock()
        private var handle: FileHandle?
        init(_ url: URL) throws { handle = try FileHandle(forReadingFrom: url) }
        func read(offset: UInt64, count: Int) throws -> Data {
            try lock.withLock {
                guard let handle else { throw LocalMediaError.revoked }
                try handle.seek(toOffset: offset)
                return try handle.read(upToCount: count) ?? Data()
            }
        }
        func invalidate() { lock.withLock { try? handle?.close(); handle = nil } }
        deinit { try? handle?.close() }
    }
    private func corpus() throws -> URL {
        #if SWIFT_PACKAGE
        let bundle = Bundle.module
        #else
        let bundle = Bundle(for: Self.self)
        #endif
        guard let root = bundle.url(forResource: "GeneratedCorpus", withExtension: nil) else {
            throw XCTSkip("Mandatory media matrix not staged: run apple-test with --media-fixtures and --media-fixtures-sha256; this skip is NOT media acceptance")
        }
        return root.appendingPathComponent("matrix")
    }
    private func waitFor(_ description: String, seconds: Double = 15,
                         _ condition: @MainActor () -> Bool) async throws {
        let cutoff = ContinuousClock.now.advanced(by: .milliseconds(Int(seconds * 1000)))
        while !condition(), ContinuousClock.now < cutoff { try await Task.sleep(for: .milliseconds(50)) }
        XCTAssertTrue(condition(), description)
        guard condition() else { throw LocalMediaError.timedOut }
    }
    private func window(containing view: UIView) throws -> UIWindow {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let controller = UIViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        view.frame = controller.view.bounds
        view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        controller.view.addSubview(view)
        return window
    }
    private func sampleLayers(_ layer: CALayer) -> [AVSampleBufferDisplayLayer] {
        (layer as? AVSampleBufferDisplayLayer).map { [$0] } ?? (layer.sublayers ?? []).flatMap(sampleLayers)
    }
    func testLocalDecodedMatrixSeeksTracksAndEpisodeReplacement() async throws {
        let root = try corpus()
        let engine = LocalPlaybackEngine()
        let host = try window(containing: engine.view)
        defer { engine.invalidate(); host.isHidden = true }
        let cases = ["video.mp4", "direct-aac.mp4", "remux-aac.mkv", "convert-flac.mkv", "surround-pcm.mov",
                     "surround-ac3.mp4", "surround-eac3.mp4", "surround-dts.mkv", "surround-truehd.mkv",
                     "alternate-audio.mkv", "text-subtitles.mkv", "text-subtitles.mp4", "styled-subtitles.mkv", "hdr10.mp4", "hlg.mp4"]
        for name in cases {
            var latest: LocalPlaybackEngine.Observation?
            var failure: LocalMediaError?
            var endedCount = 0
            engine.onEnd = { endedCount += 1 }
            var furthestPosition: UInt64 = 0
            var maximumDecoded: UInt64 = 0
            var maximumDisplayed: UInt64 = 0
            var maximumLost: UInt64 = 0
            engine.onObservation = {
                latest = $0; furthestPosition = max(furthestPosition, $0.positionUS)
                maximumDecoded = max(maximumDecoded, $0.decodedVideo)
                maximumDisplayed = max(maximumDisplayed, $0.displayedPictures)
                maximumLost = max(maximumLost, $0.lostPictures)
            }
            engine.onFailure = { failure = $0 }
            let source = try FileBytes(root.appendingPathComponent(name))
            let begin = ContinuousClock.now
            let container = try LocalMediaContainer.detect(source.read(offset: 0, count: 4096))
            XCTAssertEqual(container, name.hasSuffix(".mkv") ? .matroska : .mp4)
            try await engine.prepare(source: source, container: container, validFor: .seconds(90), authorization: { true })
            try engine.play()
            try await waitFor("\(name): real decoded and displayed frame") {
                (latest?.decodedVideo ?? 0) > 0 && (latest?.displayedPictures ?? 0) > 0
            }
            let startup = begin.duration(to: .now)
            XCTAssertTrue(sampleLayers(engine.view.layer).contains { $0.status == .rendering },
                          "\(name): CoreMedia sample-buffer output is required; no legacy display fallback")
            let first = try XCTUnwrap(latest)
            XCTAssertEqual(Double(try XCTUnwrap(first.durationUS)) / 1_000_000, 18, accuracy: 0.3, "native duration")
            try await Task.sleep(for: .seconds(3))
            XCTAssertNil(failure, name)
            XCTAssertGreaterThan(latest?.decodedVideo ?? 0, first.decodedVideo, "\(name): sustained decode")
            XCTAssertGreaterThan(latest?.positionUS ?? 0, first.positionUS, "\(name): observed timeline advances")
            if !["video.mp4", "hdr10.mp4", "hlg.mp4"].contains(name) {
                XCTAssertGreaterThan(latest?.decodedAudio ?? 0, 0, "\(name): real audio decoding")
            }
            if name == "remux-aac.mkv" {
                XCTAssertEqual(latest?.hasStatistics, true)
                XCTAssertGreaterThan(latest?.decodedAudio ?? 0, first.decodedAudio)
                XCTAssertGreaterThan(latest?.playedAudioBuffers ?? 0, first.playedAudioBuffers)
            }
            try await waitFor("\(name): complete clip reaches natural end", seconds: 35) { latest?.ended == true }
            XCTAssertEqual(endedCount, 1, "natural EOF retires transport renewal without authority failure")
            XCTAssertGreaterThan(furthestPosition, 17_000_000, "\(name): sustained playback covers the complete synthetic clip")
            let sustained = begin.duration(to: .now)
            XCTAssertGreaterThanOrEqual(maximumDecoded, 400, "\(name): decode almost all 432 nominal frames, not only startup")
            let completeMetrics = "completeClipDecoded=\(maximumDecoded) completeClipDisplayed=\(maximumDisplayed) completeClipLost=\(maximumLost) nominalFrames=432"
            // Restart the same original bytes for explicit seek/track exercises;
            // the natural-end decoder was retired before this new generation.
            latest = nil
            try await engine.prepare(source: FileBytes(root.appendingPathComponent(name)), container: container, validFor: .seconds(90), authorization: { true })
            try engine.play()
            try await waitFor("\(name): new generation produces decoded frames") { (latest?.decodedVideo ?? 0) > 0 }
            if name == "alternate-audio.mkv" {
                XCTAssertEqual(engine.audioTracks.count, 2)
                let preferences = TrackSelectionInput(preferredLanguage: "es", preferredSubtitleLanguage: nil,
                    preferredRegion: nil, subtitleMode: .auto, audio: [], subtitles: [], currentAudioId: nil,
                    currentSubtitleId: nil, manualAudioId: nil, manualAudioLanguage: nil, manualSubtitleId: nil,
                    manualSubtitleLanguage: nil, manualSubtitlesOff: false)
                let decision = try engine.applyTrackPolicy(preferences)
                let chosen = try XCTUnwrap(engine.audioTracks.first { $0.id == decision.audioId })
                XCTAssertTrue(["es", "spa"].contains(chosen.language ?? ""), "shared policy uses actual native language")
                try await waitFor("shared policy selection applied to decoder") { engine.audioTracks.first { $0.id == chosen.id }?.selected == true }
                for (index, track) in engine.audioTracks.enumerated() {
                    let position = index == 0 ? 5.0 : 11.0
                    try engine.seek(seconds: position)
                    try await waitFor("audio switch position reached") { abs(Double(latest?.positionUS ?? 0) / 1_000_000 - position) < 0.5 }
                    try engine.selectAudio(id: track.id)
                    try await waitFor("audio selection reflected by decoder") { engine.audioTracks.first { $0.id == track.id }?.selected == true }
                    XCTAssertEqual(Double(latest?.positionUS ?? 0) / 1_000_000, position, accuracy: 1, "track switch retains timeline")
                }
            }
            if name.contains("subtitles") {
                XCTAssertFalse(engine.subtitleTracks.isEmpty, "\(name): subtitles must remain selectable")
                let track = try XCTUnwrap(engine.subtitleTracks.first)
                try engine.selectSubtitle(id: track.id)
                try await waitFor("subtitle selection reflected by decoder") { engine.subtitleTracks.first { $0.id == track.id }?.selected == true }
                try engine.selectSubtitle(id: nil)
                try await waitFor("subtitles disabled") { engine.subtitleTracks.allSatisfy { !$0.selected } }
                try engine.selectSubtitle(id: track.id)
            }
            try engine.seek(seconds: 12)
            try await waitFor("\(name): forward seek observed") { (latest?.positionUS ?? 0) >= 11_500_000 }
            try engine.seek(seconds: 1)
            try await waitFor("\(name): backward seek observed") { (latest?.positionUS ?? UInt64.max) < 3_000_000 }
            let observed = try XCTUnwrap(latest)
            let report = "fixture=\(name) startup=\(startup) completeClipElapsed=\(sustained) \(completeMetrics) furthestPositionUS=\(furthestPosition) decodedVideo=\(observed.decodedVideo) decodedAudio=\(observed.decodedAudio) playedAudioBuffers=\(observed.playedAudioBuffers) readBytes=\(observed.readBytes) displayed=\(observed.displayedPictures) lost=\(observed.lostPictures) physicalHDR=not_measured energy=not_measured"
            print(report)
            let attachment = XCTAttachment(string: report)
            attachment.name = name + "-decode-observations"
            attachment.lifetime = .keepAlways
            add(attachment)
            engine.invalidate()
            XCTAssertTrue(engine.view.subviews.isEmpty, "old episode surface cleared")
            XCTAssertThrowsError(try engine.play(), "revoked engine cannot restart")
        }
    }
    func testAVPlayerActuallyOutputsPixelsForDirectFixture() async throws {
        let root = try corpus()
        let player = AVPlayer()
        defer { player.pause(); player.replaceCurrentItem(with: nil) }
        for name in ["direct-aac.mp4", "text-subtitles.mp4", "hdr10.mp4", "hlg.mp4"] {
            let begin = ContinuousClock.now
            let item = AVPlayerItem(url: root.appendingPathComponent(name))
            let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
            item.add(output)
            player.replaceCurrentItem(with: item)
            let tracks = AVPlaybackTrackAdapter()
            try await tracks.prepare(item: item, authorization: { true })
            if name == "text-subtitles.mp4" {
                let subtitle = try XCTUnwrap(tracks.subtitleTracks.first)
                try tracks.selectSubtitle(id: subtitle.id)
                try await waitFor("AVPlayer subtitle selection reflected by actual item") { tracks.subtitleTracks.first { $0.id == subtitle.id }?.selected == true }
                try tracks.selectSubtitle(id: nil)
                try await waitFor("AVPlayer subtitles disabled") { tracks.subtitleTracks.allSatisfy { !$0.selected } }
                try tracks.selectSubtitle(id: subtitle.id)
            }
            var frames = 0
            var firstDecodedFrame: Duration?
            player.play()
            let cutoff = begin.advanced(by: .seconds(15))
            while frames < 3 && ContinuousClock.now < cutoff {
                let time = player.currentTime()
                if output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) != nil {
                    if firstDecodedFrame == nil { firstDecodedFrame = begin.duration(to: .now) }
                    frames += 1
                }
                try await Task.sleep(for: .milliseconds(100))
            }
            XCTAssertGreaterThanOrEqual(frames, 3, "\(name): AVPlayer must output decoded pixel buffers")
            let sought = await player.seek(to: CMTime(seconds: 12, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
            XCTAssertTrue(sought)
            XCTAssertEqual(player.currentTime().seconds, 12, accuracy: 0.2)
            player.pause()
            let previousTrack = tracks.audioTracks.first?.id
            tracks.invalidate()
            if let previousTrack { XCTAssertThrowsError(try tracks.selectAudio(id: previousTrack)) }
            let startup = try XCTUnwrap(firstDecodedFrame)
            let report = XCTAttachment(string: "fixture=\(name) decodedPixelBuffers=\(frames) firstDecodedFrame=\(startup) totalIncludingSeek=\(begin.duration(to: .now)) physicalHDR=not_measured")
            report.name = name + "-avplayer-pixels"; report.lifetime = .keepAlways; add(report)
        }
    }
}
#endif
