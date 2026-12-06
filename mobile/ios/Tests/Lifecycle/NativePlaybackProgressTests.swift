#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
import UIKit
import XCTest
@testable import FerrexFoundation

/// Server watch progress (`POST api/v1/watch/progress`): the body, its order
/// and coalescing with a fake sender, then the production owner over the
/// controlled account API with a real authenticated media origin on both
/// engines. A position of zero is never sent: the server deletes the row.
@MainActor
final class NativePlaybackProgressTests: XCTestCase {
    private let authority = Authority(account: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                                      server: "server", epoch: 1, corpusRevision: 1)

    func testABodyNamesTheItemAndFileInSecondsAndNeverAZeroPosition() throws {
        let request = productRequest(file: UUID(), kind: .episode, authority: authority, startMS: 0, extension: "mp4")
        let body = try XCTUnwrap(WatchProgressWire(request: request, positionUS: 61_500_000, durationUS: 120_000_000))
        XCTAssertEqual(body.media_id, request.logical.uuidString.lowercased())
        XCTAssertEqual(body.media_type, "Episode")
        XCTAssertEqual(body.last_media_uuid, request.file.uuidString.lowercased())
        XCTAssertEqual(body.position, 61.5)
        XCTAssertEqual(body.duration, 120)
        let json = try XCTUnwrap(try JSONSerialization.jsonObject(with: JSONEncoder().encode(body)) as? [String: Any])
        XCTAssertEqual(Set(json.keys), ["media_id", "media_type", "position", "duration", "last_media_uuid"])
        XCTAssertEqual(WatchProgressWire(request: request, positionUS: 130_000_000, durationUS: 120_000_000)?.position, 120,
                       "a position past the end is clamped to the duration")
        XCTAssertNil(WatchProgressWire(request: request, positionUS: 0, durationUS: 120_000_000), "zero clears the row")
        XCTAssertNil(WatchProgressWire(request: request, positionUS: 10_000_000, durationUS: nil))
        XCTAssertNil(WatchProgressWire(request: request, positionUS: 10_000_000, durationUS: 0))
        let movie = productRequest(file: UUID(), kind: .movie, authority: authority, startMS: 0, extension: "mp4")
        XCTAssertEqual(WatchProgressWire(request: movie, positionUS: 1, durationUS: 2)?.media_type, "Movie")
    }

    func testWritesGoOutInOrderAndOnlyTheLatestWaitingSampleIsKept() async throws {
        final class Recorder {
            var sent: [Double] = []
            var gate: CheckedContinuation<Void, Never>?
        }
        let recorder = Recorder()
        let progress = NativePlaybackProgress { sample in
            recorder.sent.append(sample.body.position)
            if recorder.sent.count == 1 { await withCheckedContinuation { recorder.gate = $0 } }
        }
        let request = productRequest(file: UUID(), kind: .movie, authority: authority, startMS: 0, extension: "mp4")
        func sample(_ seconds: UInt64) throws -> NativePlaybackProgress.Sample {
            .init(body: try XCTUnwrap(WatchProgressWire(request: request, positionUS: seconds * 1_000_000, durationUS: 100_000_000)),
                  generation: nil)
        }
        progress.report(try sample(1))
        try await eventually { recorder.gate != nil }
        progress.report(try sample(2))
        progress.report(try sample(3)) // replaces 2 while 1 is slow
        recorder.gate?.resume()
        await progress.written()
        XCTAssertEqual(recorder.sent, [1, 3], "a late, earlier write overtook a later one, or a stale sample was sent")
        progress.report(try sample(4))
        await progress.written()
        XCTAssertEqual(recorder.sent, [1, 3, 4])
    }

    func testThePlayerWritesWhilePlayingOnPauseAndOnCloseWithTheRequestsIdentity() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        let request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority, startMS: 40_000,
                                     extension: "mp4")
        try await owner.play(request)
        try await eventually(seconds: 10) { fixture.progressWrites.count >= 2 }
        for write in fixture.progressWrites {
            XCTAssertEqual(write.media_id, request.logical.uuidString.lowercased())
            XCTAssertEqual(write.media_type, "Movie")
            XCTAssertEqual(write.last_media_uuid, origin.mediaID.uuidString.lowercased())
            XCTAssertGreaterThanOrEqual(write.position, 39.5)
            XCTAssertLessThan(write.position, 120)
            XCTAssertEqual(write.duration, 120, accuracy: 0.5)
        }
        let positions = fixture.progressWrites.map(\.position)
        XCTAssertEqual(positions, positions.sorted(), "progress went backwards")
        let beforePause = fixture.progressWrites.count
        owner.pause() // writes at once
        await owner.progressWritten()
        XCTAssertGreaterThan(fixture.progressWrites.count, beforePause, "pausing wrote nothing")
        let paused = try XCTUnwrap(fixture.progressWrites.last)
        let afterPause = fixture.progressWrites.count
        try await Task.sleep(for: .milliseconds(2_500))
        XCTAssertEqual(fixture.progressWrites.count, afterPause, "a paused item kept writing")
        owner.stopPlayback() // closing writes too
        await owner.progressWritten()
        XCTAssertEqual(fixture.progressWrites.count, afterPause + 1, "closing wrote nothing")
        XCTAssertEqual(try XCTUnwrap(fixture.progressWrites.last).position, paused.position, accuracy: 0.3)
        XCTAssertEqual(owner.session.state.identity, identity)
    }

    func testTheEndOfTheFileWritesItsWholeDuration() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 13_000, extension: "mp4"))
        try await eventually(seconds: 20) { owner.playback.phase == .ended }
        await owner.progressWritten()
        let last = try XCTUnwrap(fixture.progressWrites.last)
        XCTAssertEqual(last.position, last.duration, "the end of the file is its whole duration")
        XCTAssertEqual(last.duration, 16, accuracy: 0.5)
    }

    func testNothingIsWrittenAtZero() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        let request = productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority, startMS: 0, extension: "mp4")
        // Closed before anything played: its position is zero, which would
        // delete the account's progress row.
        try await owner.play(request)
        owner.stopPlayback()
        await owner.progressWritten()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(fixture.progressWrites.isEmpty, "a zero position was written")
        try await owner.play(request)
        try await eventually(seconds: 10) { fixture.progressWrites.count >= 2 }
        XCTAssertTrue(fixture.progressWrites.allSatisfy { $0.position > 0 })
    }

    func testNoSampleIsSentUnderAnotherSession() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        fixture.holdProgress = true
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 30_000, extension: "mp4"))
        try await eventually(seconds: 10) { fixture.progressWrites.count == 1 } // held in flight
        owner.pause() // a later sample waits behind it
        try await signIn(owner, as: "bob")
        fixture.releaseProgress()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(fixture.progressWrites.count, 1, "alice's waiting sample was sent after bob signed in")
        XCTAssertEqual(owner.playback.phase, .idle)
    }

    func testARefusedWriteKeepsPlayingWhileTheLifecycleVerifiesAccess() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        owner.progressCadenceUS = 1_000_000
        fixture.progressStatus = 403
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 30_000, extension: "mp4"))
        let verifications = fixture.api.count("api/v1/users/me/content-access")
        try await eventually(seconds: 10) {
            !fixture.progressWrites.isEmpty && fixture.api.count("api/v1/users/me/content-access") > verifications
        }
        try await eventually(seconds: 5) { owner.session.state.identity != nil }
        XCTAssertEqual(owner.session.state.identity?.authority, identity.authority)
        XCTAssertNotNil(owner.player.currentItem, "a refused progress write stopped playback")
        XCTAssertNil(owner.playbackStop)
        try await eventually { owner.playback.phase == .playing }
    }

    func testLocalPlaybackWritesFromItsDecoderAndNeverBeforeItsStart() async throws {
        // 120 s, reported as Matroska: Rust routes it to the local decoder.
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        owner.progressCadenceUS = 1_000_000
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .movie, authority: identity.authority,
                                            startMS: 45_000, extension: "mkv"))
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually(seconds: 15) { fixture.progressWrites.count >= 2 }
        owner.stopPlayback()
        await owner.progressWritten()
        for write in fixture.progressWrites {
            XCTAssertGreaterThanOrEqual(write.position, 44, "a position from before the resume seek overwrote the resume point")
            XCTAssertEqual(write.duration, 120, accuracy: 0.5)
        }
    }

    func testLocalEndOfFileWritesItsWholeDuration() async throws {
        let root = try corpus()
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(contentsOf: root.appendingPathComponent("remux-aac.mkv")))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let host = try window(containing: owner.localSurface)
        defer { host.isHidden = true }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, kind: .episode, authority: identity.authority,
                                            startMS: 14_000, extension: "mkv"))
        XCTAssertEqual(owner.playback.engine, .local)
        try await eventually(seconds: 25) { owner.playback.phase == .ended }
        await owner.progressWritten()
        let last = try XCTUnwrap(fixture.progressWrites.last)
        XCTAssertEqual(last.media_type, "Episode")
        XCTAssertEqual(last.position, last.duration, "the decoder's last clock replaced the duration")
        XCTAssertEqual(last.duration, 18, accuracy: 0.5)
    }

    // MARK: - Helpers

    private func signedInOwner(_ origin: AuthenticatedPlaybackFixture) async throws -> (NativeAuthorityOwner, HintConnection) {
        let fixture = HintConnection()
        fixture.playback = (origin, try await origin.start())
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await signIn(owner, as: "alice")
        return (owner, fixture)
    }
    private func signIn(_ owner: NativeAuthorityOwner, as user: String) async throws {
        try await owner.login(username: user, password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
    }
    private func productRequest(file: UUID, kind: NativePlaybackKind, authority: Authority, startMS: UInt64,
                                extension name: String) -> NativePlaybackRequest {
        NativePlaybackRequest(authority: authority, file: file, logical: UUID(), kind: kind, title: "Fixture movie",
                              startMS: startMS, facts: EngineFacts(fileExtension: name, videoCodec: "h264", audioCodec: nil,
                                                                   colorTransfer: nil, localEngine: true, primaryRefused: false))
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
    private func eventually(seconds: Double = 5, _ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<Int(seconds * 50) {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled playback transition did not complete")
        throw NativeRequestError.stale
    }
}
#endif
