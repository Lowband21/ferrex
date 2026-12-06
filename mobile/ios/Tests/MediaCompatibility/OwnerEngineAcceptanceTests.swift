#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
import UIKit
import XCTest
@testable import FerrexFoundation

/// The production owner plays the hash-pinned media matrix end to end: the
/// real Rust lifecycle over the controlled account API (`HintConnection`), a
/// real authenticated origin per clip (tickets, cookie-scoped ranges), Rust's
/// engine rule, and real decoded frames from AVPlayer or the local decoder.
/// Simulator evidence only; physical playback is a separate gate.
@MainActor
final class OwnerEngineAcceptanceTests: XCTestCase {
    private struct Clip {
        let name: String
        let video: String
        let audio: String?
        let transfer: String?
        let engine: NativePlaybackEngine
    }

    /// The library's facts for each clip (decoder names, first audio stream),
    /// and the engine Rust's table names for it (`tests/playback_engine.rs`).
    private let matrix: [Clip] = [
        Clip(name: "video.mp4", video: "h264", audio: nil, transfer: nil, engine: .primary),
        Clip(name: "direct-aac.mp4", video: "h264", audio: "aac", transfer: nil, engine: .primary),
        Clip(name: "text-subtitles.mp4", video: "h264", audio: "aac", transfer: nil, engine: .primary),
        Clip(name: "surround-ac3.mp4", video: "h264", audio: "ac3", transfer: nil, engine: .primary),
        Clip(name: "surround-eac3.mp4", video: "h264", audio: "eac3", transfer: nil, engine: .primary),
        Clip(name: "surround-pcm.mov", video: "h264", audio: "pcm_s16le", transfer: nil, engine: .primary),
        Clip(name: "hdr10.mp4", video: "hevc", audio: nil, transfer: "smpte2084", engine: .primary),
        Clip(name: "hlg.mp4", video: "hevc", audio: nil, transfer: "arib-std-b67", engine: .primary),
        Clip(name: "remux-aac.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
        Clip(name: "convert-flac.mkv", video: "h264", audio: "flac", transfer: nil, engine: .local),
        Clip(name: "alternate-audio.mkv", video: "h264", audio: "flac", transfer: nil, engine: .local),
        Clip(name: "surround-dts.mkv", video: "h264", audio: "dca", transfer: nil, engine: .local),
        Clip(name: "surround-truehd.mkv", video: "h264", audio: "truehd", transfer: nil, engine: .local),
        Clip(name: "text-subtitles.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
        Clip(name: "styled-subtitles.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
    ]

    func testEveryMatrixClipPlaysThroughTheOwnerOnTheEngineRustPicks() async throws {
        let root = try corpus()
        for clip in matrix {
            let origin = try AuthenticatedPlaybackFixture(bytes: Data(contentsOf: root.appendingPathComponent(clip.name)))
            defer { origin.stop() }
            let (owner, fixture) = try await signedInOwner(origin)
            defer { owner.stop() }
            let host = try window(containing: owner.localSurface)
            defer { host.isHidden = true }
            let identity = try XCTUnwrap(owner.session.state.identity)
            let begin = ContinuousClock.now
            try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: clip.name,
                                         video: clip.video, audio: clip.audio, transfer: clip.transfer, startMS: 0))
            XCTAssertEqual(owner.playback.engine, clip.engine, "\(clip.name): Rust's engine")
            try await frame(owner, clip.name)
            let startup = begin.duration(to: .now)
            XCTAssertEqual(owner.playback.engine, clip.engine, "\(clip.name): a fallback replaced the engine")
            let first = owner.playback.observation?.positionUS ?? 0
            try await eventually("\(clip.name): the observed position advances", seconds: 10) {
                (owner.playback.observation?.positionUS ?? 0) > first + 1_000_000
            }
            owner.pause()
            try await eventually("\(clip.name): paused") { owner.playback.phase == .paused }
            owner.resume()
            try await eventually("\(clip.name): playing again", seconds: 10) { owner.playback.phase == .playing }
            owner.seek(seconds: 14)
            try await eventually("\(clip.name): the seek is observed", seconds: 10) {
                (owner.playback.observation?.positionUS ?? 0) >= 13_500_000
            }
            try await eventually("\(clip.name): the clip plays to its end", seconds: 25) { owner.playback.phase == .ended }
            XCTAssertNil(owner.playbackStop, "\(clip.name): the end of the file is not a failure")
            XCTAssertEqual(owner.session.state.identity, identity, "\(clip.name): the session changed")
            XCTAssertTrue(owner.localSurface.subviews.isEmpty, "\(clip.name): the decoder surface outlived the item")
            XCTAssertNil(owner.player.currentItem)
            let evidence = origin.snapshot()
            XCTAssertEqual(fixture.tickets, 1, "\(clip.name): one ticket, no fallback")
            XCTAssertGreaterThan(evidence.mediaRequests, 0)
            XCTAssertEqual(evidence.leakedAccountHeaders, 0)
            XCTAssertEqual(evidence.cookiesOutsideMediaPath, 0)
            XCTAssertEqual(evidence.cookiesToOtherHostName, 0)
            XCTAssertEqual(evidence.foreignCookies, 0)
            let report = "owner-engine fixture=\(clip.name) engine=\(clip.engine) startup=\(startup) tickets=\(fixture.tickets) mediaRequests=\(evidence.mediaRequests) ranges=\(evidence.rangeRequests) fallback=false"
            print(report)
            let attachment = XCTAttachment(string: report)
            attachment.name = clip.name + "-owner-engine"
            attachment.lifetime = .keepAlways
            add(attachment)
        }
    }

    func testMatroskaReportedAsMP4FallsBackToTheLocalEngineWithoutRevokingAnything() async throws {
        let root = try corpus()
        let bytes = try Data(contentsOf: root.appendingPathComponent("remux-aac.mkv"))
        for start: UInt64 in [0, 5_000] {
            let origin = try AuthenticatedPlaybackFixture(bytes: bytes)
            defer { origin.stop() }
            let (owner, fixture) = try await signedInOwner(origin)
            defer { owner.stop() }
            let host = try window(containing: owner.localSurface)
            defer { host.isHidden = true }
            let identity = try XCTUnwrap(owner.session.state.identity)
            let lease = try XCTUnwrap(owner.lifetime)
            // Misleading library facts: Rust routes it to AVPlayer, which
            // refuses the Matroska bytes before any frame.
            try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "movie.mp4",
                                         video: "h264", audio: "aac", transfer: nil, startMS: start))
            try await eventually("start \(start): fell back to the local engine", seconds: 25) {
                owner.playback.engine == .local && owner.playback.phase == .playing
            }
            try await frame(owner, "remux-aac.mkv as mp4, start \(start)")
            XCTAssertNil(owner.playbackStop)
            XCTAssertEqual(fixture.tickets, 2, "one ticket per engine")
            XCTAssertEqual(owner.session.state.identity, identity, "a fallback changed the session")
            XCTAssertTrue(owner.lifetime === lease, "a fallback withdrew native permits")
            XCTAssertNotNil(fixture.profile)
            XCTAssertGreaterThanOrEqual(owner.playback.observation?.positionUS ?? 0, start * 1000 > 1_000_000 ? start * 1000 - 1_000_000 : 0,
                                        "the fallback did not keep the start")
            print("owner-engine fallback start=\(start) tickets=\(fixture.tickets)")
        }
    }

    func testSignOutDuringLocalPlaybackClearsTheSurfaceBeforeTheSessionEnds() async throws {
        let root = try corpus()
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(contentsOf: root.appendingPathComponent("remux-aac.mkv")))
        defer { origin.stop() }
        let (owner, _) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "remux-aac.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        try await frame(owner, "remux-aac.mkv")
        var clearedWhenSessionEnded: Bool?
        owner.onChange = { [unowned owner] in
            if clearedWhenSessionEnded == nil, owner.session.state.identity == nil {
                clearedWhenSessionEnded = owner.localSurface.subviews.isEmpty && owner.playback.engine == nil
            }
        }
        try await owner.logout()
        XCTAssertEqual(clearedWhenSessionEnded, true, "the session ended while the decoder surface still showed frames")
        XCTAssertTrue(owner.localSurface.subviews.isEmpty)
        XCTAssertEqual(owner.playback.phase, .idle)
        let reads = origin.snapshot().mediaRequests
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(origin.snapshot().mediaRequests, reads, "the decoder kept reading after sign-out")
    }

    func testLocalPlaybackKeepsDecodingAcrossAnInPlaceRenewalAskedForAgain() async throws {
        let root = try corpus()
        // A 12 s window: the transport renews about 6 s in, and the server
        // renews the live grant in place. The first renewal goes unanswered
        // (a network handover); it is asked for again before the cutoff.
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(contentsOf: root.appendingPathComponent("remux-aac.mkv")),
                                                      renewsInPlace: true, ticketLifetime: 12)
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "remux-aac.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        try await frame(owner, "remux-aac.mkv")
        let ticket = "api/v1/stream/\(origin.mediaID.uuidString.lowercased())/ticket"
        fixture.unanswered[ticket] = 1
        try await eventually("renewed and still decoding past the first window", seconds: 25) {
            fixture.tickets >= 2 && (owner.playback.observation?.positionUS ?? 0) > 13_000_000
        }
        XCTAssertEqual(fixture.unanswered[ticket], 0, "the first renewal was answered")
        XCTAssertNil(owner.playbackStop)
        XCTAssertEqual(owner.playback.engine, .local)
        XCTAssertEqual(origin.snapshot().distinctGrants, 1, "an in-place renewal is the same grant")
        // The unanswered ticket reported reachability, so the lifecycle may
        // have verified access again (a new snapshot) in the same session.
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
    }

    func testAnAccessReverificationDuringLocalPlaybackKeepsTheDecodersClock() async throws {
        let root = try corpus()
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(contentsOf: root.appendingPathComponent("remux-aac.mkv")))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let authority = try XCTUnwrap(owner.session.state.identity?.authority)
        try await owner.play(request(file: origin.mediaID, authority: authority, extension: "remux-aac.mkv",
                                     video: "h264", audio: "aac", transfer: nil, startMS: 0))
        try await frame(owner, "remux-aac.mkv")
        let lease = try XCTUnwrap(owner.lifetime)
        let verifications = fixture.api.count("api/v1/users/me/content-access")
        // Access is verified again and the lease extended in place: the media
        // session must keep following the local decoder, not AVPlayer's idle clock.
        owner.driver?.send(.accessStale(epoch: authority.epoch))
        try await eventually("verified again", seconds: 10) {
            fixture.api.count("api/v1/users/me/content-access") > verifications
        }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(owner.lifetime === lease, "the verification replaced the lease")
        let before = owner.playback.observation?.positionUS ?? 0
        XCTAssertGreaterThan(before, 0)
        try await eventually("the decoder's clock still advances after the verification", seconds: 10) {
            (owner.playback.observation?.positionUS ?? 0) > before + 1_000_000
        }
        XCTAssertEqual(owner.playback.engine, .local)
        XCTAssertNil(owner.playbackStop)
    }

    func testALocalResumeOpensAtItsStart() async throws {
        // 120 s, so a start of 45 s is a real resume; reported as Matroska so
        // Rust routes it to the local engine, which sniffs the MP4 bytes.
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, _) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(request(file: origin.mediaID, authority: identity.authority, extension: "movie.mkv",
                                     video: "h264", audio: nil, transfer: nil, startMS: 45_000))
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually("observed at the start", seconds: 10) {
            (owner.playback.observation?.positionUS ?? 0) >= 44_000_000
        }
        try await frame(owner, "movie.mkv at 45 s")
        XCTAssertLessThan(owner.playback.observation?.positionUS ?? .max, 60_000_000)
        // The decoder's clock is the file's own: not relative to the start.
        XCTAssertEqual(Double(owner.playback.observation?.durationUS ?? 0) / 1_000_000, 120, accuracy: 0.5)
        XCTAssertNil(owner.playbackStop)
    }

    // MARK: - Helpers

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

    private func signedInOwner(_ origin: AuthenticatedPlaybackFixture) async throws -> (NativeAuthorityOwner, HintConnection) {
        let fixture = HintConnection()
        fixture.playback = (origin, try await origin.start())
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually("signed in") { owner.session.state.identity != nil && owner.canBrowse }
        return (owner, fixture)
    }

    private func request(file: UUID, authority: Authority, extension name: String, video: String, audio: String?,
                         transfer: String?, startMS: UInt64) -> NativePlaybackRequest {
        NativePlaybackRequest(authority: authority, file: file, logical: UUID(), kind: .movie, title: name,
                              startMS: startMS, facts: EngineFacts(fileExtension: (name as NSString).pathExtension,
                                                                   videoCodec: video, audioCodec: audio, colorTransfer: transfer,
                                                                   localEngine: true, primaryRefused: false))
    }

    /// A real decoded frame on the engine that plays: an AVPlayer pixel
    /// buffer, or the local decoder's decoded and displayed pictures with its
    /// CoreMedia sample-buffer layer rendering.
    private func frame(_ owner: NativeAuthorityOwner, _ name: String) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        if owner.playback.engine == .local {
            while ContinuousClock.now < deadline {
                if let latest = owner.localLatest, latest.decodedVideo > 0, latest.displayedPictures > 0,
                   sampleLayers(owner.localSurface.layer).contains(where: { $0.status == .rendering }) { return }
                try await Task.sleep(for: .milliseconds(50))
            }
            XCTFail("\(name): no decoded and displayed local frame")
            throw LocalMediaError.timedOut
        }
        let item = try XCTUnwrap(owner.player.currentItem, "\(name): no AVPlayer item")
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        item.add(output)
        defer { item.remove(output) }
        while ContinuousClock.now < deadline {
            guard owner.player.currentItem === item, item.status != .failed else { break }
            let time = owner.player.currentTime()
            if time.isNumeric, output.hasNewPixelBuffer(forItemTime: time),
               output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) != nil { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        // Never print the item's error or access log: they carry the media URL.
        XCTFail("\(name): no decoded AVPlayer frame")
        throw PlaybackTransportError.streamFailed
    }

    private func sampleLayers(_ layer: CALayer) -> [AVSampleBufferDisplayLayer] {
        (layer as? AVSampleBufferDisplayLayer).map { [$0] } ?? (layer.sublayers ?? []).flatMap(sampleLayers)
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
#endif
