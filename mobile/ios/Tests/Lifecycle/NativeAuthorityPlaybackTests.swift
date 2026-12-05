#if os(iOS)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

/// The production owner and the real Rust lifecycle over the controlled account
/// API (`HintConnection`), with a real authenticated media origin: tickets,
/// cookie-scoped range requests, decoded AVPlayer frames, the shared resume
/// rule and the scoped checkpoint store are all real. This is not production
/// login, the QUIC bridge, the local engine or a physical device.
@MainActor
final class NativeAuthorityPlaybackTests: XCTestCase {
    func testBrowsePlaySeekAndResumeAcrossReconnectAccountsAndServers() async throws {
        // 120 s: the shared rule resumes after 30 s played with 60 s left.
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let fixture = HintConnection()
        let stream = try await origin.start()
        fixture.playback = (origin, stream)
        let cache = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: cache) }
        let owner = NativeAuthorityOwner(store: fixture.store, cacheDirectory: cache,
                                         player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        defer { owner.stop() }
        try await owner.connect(input: "https://one.example")
        let device = try XCTUnwrap(owner.deviceID)
        try await signIn(owner, as: "alice")
        let item = try await chosenItem(owner)
        XCTAssertEqual(item.id, origin.mediaID)
        try await owner.play(item)
        try await decoded(owner.player, after: 1)
        owner.seek(seconds: 35)
        try await decoded(owner.player, after: 35)
        let saved = await pauseAndSave(owner)
        XCTAssertGreaterThan(saved, 35)
        XCTAssertLessThan(saved, 45)

        // Reconnecting keeps the device and resumes where it paused.
        try await owner.reconnect()
        XCTAssertEqual(owner.deviceID, device)
        try await eventually { owner.canBrowse }
        try await owner.play(chosenItem(owner))
        XCTAssertEqual(owner.player.currentTime().seconds, saved, accuracy: 0.25)
        try await decoded(owner.player, after: saved)
        let aliceSaved = await pauseAndSave(owner)

        // Another account on the same server and file starts at the beginning,
        // and its own checkpoint never replaces the first account's.
        try await signIn(owner, as: "bob")
        try await owner.play(chosenItem(owner))
        XCTAssertLessThan(owner.player.currentTime().seconds, 5)
        try await decoded(owner.player, after: 0.2)
        owner.seek(seconds: 50)
        try await decoded(owner.player, after: 50)
        let bobSaved = await pauseAndSave(owner)
        try await signIn(owner, as: "alice")
        try await owner.play(chosenItem(owner))
        XCTAssertEqual(owner.player.currentTime().seconds, aliceSaved, accuracy: 0.25)
        XCTAssertGreaterThan(abs(bobSaved - aliceSaved), 5)
        try await decoded(owner.player, after: aliceSaved)

        // Another server never reads that account's checkpoints.
        try await owner.connect(input: "https://two.example")
        try await signIn(owner, as: "alice")
        try await owner.play(chosenItem(owner))
        XCTAssertLessThan(owner.player.currentTime().seconds, 5)
        try await decoded(owner.player, after: 0.2)

        owner.revoke()
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNil(owner.observation)
        XCTAssertFalse(owner.canBrowse)
        let evidence = origin.snapshot()
        XCTAssertEqual(evidence.tickets, 5, "one ticket per chosen item")
        XCTAssertEqual(fixture.tickets, 5)
        XCTAssertGreaterThan(evidence.rangeRequests, 0)
        XCTAssertEqual(evidence.leakedAccountHeaders, 0)
    }

    private func signIn(_ owner: NativeAuthorityOwner, as user: String) async throws {
        try await owner.login(username: user, password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
    }
    private func chosenItem(_ owner: NativeAuthorityOwner) async throws -> NativeAuthorityOwner.Item {
        try await owner.browse()
        return try XCTUnwrap(owner.items.first)
    }
    /// Pause as the user does, then wait until that checkpoint is written.
    private func pauseAndSave(_ owner: NativeAuthorityOwner) async -> Double {
        owner.pause()
        await owner.checkpointsWritten()
        return owner.player.currentTime().seconds
    }
    /// A new decoded frame past `seconds` on the current item.
    private func decoded(_ player: AVPlayer, after seconds: Double) async throws {
        let item = try XCTUnwrap(player.currentItem)
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        item.add(output)
        defer { item.remove(output) }
        let deadline = ContinuousClock.now.advanced(by: .seconds(45))
        while ContinuousClock.now < deadline {
            guard player.currentItem === item, item.status != .failed else { break }
            let time = player.currentTime()
            if time.isNumeric, time.seconds > seconds, output.hasNewPixelBuffer(forItemTime: time),
               output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) != nil { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        // Never print the item's error or access log: they carry the media URL.
        XCTFail("No decoded frame after \(seconds) s")
        throw PlaybackTransportError.streamFailed
    }
    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<250 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled authority transition did not complete")
        throw NativeRequestError.stale
    }
}
#endif
