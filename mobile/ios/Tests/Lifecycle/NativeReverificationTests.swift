#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
import XCTest
@testable import FerrexFoundation

/// Access verified again while an item plays, through the production owner
/// and the real Rust lifecycle (`HintConnection`) with a real authenticated
/// media origin. A library scan is the same session: the verification carries
/// a new corpus revision under the same epoch (`connection_lifecycle.rs`,
/// "Epochs"), so native permits and the loaded item stay. An access change is
/// another session (a new epoch): an item parked before it is never loaded.
@MainActor
final class NativeReverificationTests: XCTestCase {
    func testALibraryScanKeepsNativePermitsAndThePlayingItem() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let fixture = HintConnection()
        fixture.playback = (origin, try await origin.start())
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        defer { owner.stop() }
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
        try await owner.browse()
        try await owner.play(XCTUnwrap(owner.items.first))
        let item = try XCTUnwrap(owner.player.currentItem)
        try await eventually { owner.observation?.playing == true }
        let authority = try XCTUnwrap(owner.session.state.identity?.authority)
        let lease = try XCTUnwrap(owner.lifetime)
        let tickets = fixture.tickets

        XCTAssertEqual(authority.corpusRevision, 1)
        // The server scanned the library; access is verified again at once.
        fixture.api.corpusRevision = 2
        owner.driver?.send(.accessStale(epoch: authority.epoch))
        try await eventually { owner.session.state.identity?.authority.corpusRevision == 2 }
        XCTAssertEqual(owner.session.state.identity?.authority.epoch, authority.epoch, "a scan started another session")
        XCTAssertTrue(owner.lifetime === lease, "a scan withdrew native permits")
        XCTAssertTrue(owner.player.currentItem === item, "a scan released the playing item")
        XCTAssertNil(owner.playbackStop)
        XCTAssertTrue(owner.canBrowse)
        XCTAssertEqual(fixture.tickets, tickets, "a scan loaded the item again")
        let position = owner.observation?.positionUS ?? 0
        try await eventually { (owner.observation?.positionUS ?? 0) > position + 500_000 }
    }

    func testAnAccessChangeReleasesAParkedItemInsteadOfLoadingItUnderTheNewEpoch() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let fixture = HintConnection()
        fixture.playback = (origin, try await origin.start())
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false)
        try owner.start()
        defer { owner.stop() }
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: "alice", password: "fixture")
        try await eventually { owner.session.state.identity != nil && owner.canBrowse }
        let authority = try XCTUnwrap(owner.session.state.identity?.authority)
        try await owner.play(NativePlaybackRequest(
            authority: authority, file: origin.mediaID, logical: UUID(), kind: .movie, title: "Fixture movie",
            startMS: 40_000, facts: EngineFacts(fileExtension: "mp4", videoCodec: "h264", audioCodec: nil,
                                                colorTransfer: nil, localEngine: true, primaryRefused: false)))
        try await eventually { owner.playback.phase == .playing }
        owner.pause()
        try await eventually { owner.playback.phase == .paused }
        // A token rotation withdraws the paused item's credential: it is parked
        // and offered again once the rotation completes.
        owner.driver?.send(.unauthorized(epoch: authority.epoch))
        try await eventually {
            fixture.api.refreshCount == 1 && owner.playback.phase == .stopped(.parked) && owner.playback.substrateReady
        }
        let tickets = fixture.tickets

        // The account's access policy changed: Rust verifies it under a new epoch.
        fixture.api.policyRevision = 2
        owner.driver?.send(.accessStale(epoch: authority.epoch))
        try await eventually {
            (owner.session.state.identity?.authority.epoch ?? authority.epoch) != authority.epoch && owner.canBrowse
        }
        XCTAssertEqual(owner.playbackStop, .grantLapsed, "the parked item was still offered under the new epoch")
        XCTAssertEqual(owner.playback.phase, .stopped(.grantLapsed))
        owner.resume() // Play, in the app or on the lock screen
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(fixture.tickets, tickets, "the old session's item was loaded under the new epoch")
        XCTAssertNil(owner.player.currentItem)
    }

    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<500 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled authority transition did not complete")
        throw NativeRequestError.stale
    }
}
#endif
