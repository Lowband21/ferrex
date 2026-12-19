import Foundation
import XCTest
#if os(iOS)
import SwiftUI
import UIKit
#endif
import FerrexFoundation
import FerrexRemoteCoreFfi
@testable import FerrexClient

/// Exercise the real socket codec, Rust admission and shell launch against a
/// scripted peer. No test server, bearer, media file or audio output is used.
final class WatchPartyTests: XCTestCase {
    @MainActor
    private final class Peer: WatchPartySocket {
        let boot = UUID().uuidString.lowercased()
        let room = UUID().uuidString.lowercased()
        var frames: [ClientFrame] = []
        private var queued: [NativeWebSocketMessage] = []
        private var waiting: CheckedContinuation<NativeWebSocketMessage, any Error>?
        private var closed = false

        func send(_ message: NativeWebSocketMessage) async throws {
            guard case .text(let text) = message else { throw NativeRequestError.unsupportedMessage }
            let frame = try decodeRemoteClient(bytes: Data(text.utf8))
            frames.append(frame)
            switch frame {
            case .hello(let hello):
                XCTAssertFalse(hello.state.acceptsRemoteStart)
                XCTAssertNil(hello.state.session)
                let key = CorpusSession.identity()
                try respond(["Welcome": ["you": ["account_id": key.account, "client_device_id": key.deviceID.uuidString],
                                         "boot_id": boot, "party_version": 1, "server_us": 1_000_000]])
            case .ping(let sent, _):
                try respond(["Pong": ["c0": sent, "s1": sent, "s2": sent]])
            case .intent(let request, .party(.join(let code))):
                XCTAssertEqual(code, "ABC234")
                try respond(["Party": ["Joined": ["request": request, "snapshot": snapshot(1, shared: false)]]])
            default: break
            }
        }

        func snapshot(_ revision: Int, shared: Bool) -> [String: Any] {
            let viewers: [[String: Any]] = [
                ["id": LibraryFixtures.id(40), "name": "Host", "platform": "Desktop",
                 "health": "Ready", "host": true, "can_host": false, "yours": false],
                ["id": LibraryFixtures.id(41), "name": "Guest", "platform": "iPhone",
                 "health": "Loading", "host": false, "can_host": false, "yours": true]
            ]
            return ["room": room, "members": viewers, "shared": shared, "waiting": false,
                    "media": ["item": PlayerHarness.item, "file": PlayerHarness.file, "episode": true,
                              "title": "Episode", "duration_us": 60_000_000] as [String: Any],
                    "timeline": ["clock_id": boot, "anchor_us": 1_000_000, "position_us": 12_500_000,
                                 "rate_ppm": 0] as [String: Any],
                    "revision": revision, "sequence": revision]
        }

        func respond(_ value: [String: Any]) throws {
            let message = NativeWebSocketMessage.binary(try JSONSerialization.data(withJSONObject: value))
            if let waiting {
                self.waiting = nil
                waiting.resume(returning: message)
            } else { queued.append(message) }
        }

        func receive() async throws -> NativeWebSocketMessage {
            guard !closed else { throw NativeRequestError.closed }
            if !queued.isEmpty { return queued.removeFirst() }
            return try await withCheckedThrowingContinuation { waiting = $0 }
        }

        func close() {
            closed = true
            waiting?.resume(throwing: NativeRequestError.closed)
            waiting = nil
        }

        var controls: [PartyRequest] {
            frames.compactMap { frame in
                guard case .intent(_, .party(let value)) = frame, case .control = value else { return nil }
                return value
            }
        }
    }

    @MainActor
    private func makeParty(_ harness: PlayerHarness, peer: Peer, file: String) -> WatchParty {
        let episode = DetailEpisode(id: PlayerHarness.item, library: CorpusSession.shows,
                                    series: LibraryFixtures.id(39), seasonNumber: 1, episodeNumber: 3,
                                    title: "Episode", file: DetailPlaybackFile(id: file, fileName: "episode.mp4"))
        let records = FakeDetailRecords([.loaded(.episode(episode, series: nil, siblings: []), freshness: .fresh)])
        let link = WatchPartyLink(now: { 1_000_000 }, identity: { CorpusSession.identity() }, dial: { request in
            XCTAssertEqual(request.path, "/api/v1/remote")
            XCTAssertEqual(request.maximumMessageBytes, Int(remoteMessageLimit()))
            return peer
        })
        let party = WatchParty(player: harness.controller, records: records, link: link, now: { 1_000_000 },
                               caller: { PlayerHarness.caller })
        harness.controller.party = party
        return party
    }

    @MainActor
    private func join(_ harness: PlayerHarness, peer: Peer, file: String) async throws -> WatchParty {
        let party = makeParty(harness, peer: peer, file: file)
        party.open()
        try await playerEventually { party.state.available }
        party.edit("abc 234")
        party.join()
        try await playerEventually { !party.checking && (!party.showing || party.notice != nil) }
        return party
    }

    #if os(iOS)
    /// A browser cannot present its full-screen player on top of a dismissing
    /// invitation. Use SwiftUI's real dismissal callback, including a second
    /// presentation from inside the player.
    @MainActor
    func testJoiningInACompactSheetHandsOffToThePlayerExactlyOnce() async throws {
        let player = PlayerHarness()
        let party = makeParty(player, peer: Peer(), file: PlayerHarness.file)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(x: 0, y: 0, width: 320, height: 568)
        let host = UIHostingController(rootView: Color.black
            .watchPartySheet(party, player: false)
            .fullScreenCover(isPresented: Binding(get: { player.controller.presented }, set: { _ in })) {
                PlayerScreen(controller: player.controller)
            }
            .dynamicTypeSize(.accessibility1))
        window.rootViewController = host
        window.isHidden = false
        defer {
            party.reset()
            player.controller.close()
            host.dismiss(animated: false)
            window.isHidden = true
        }
        host.view.layoutIfNeeded()
        party.open()
        try await playerEventually("The invitation did not appear", seconds: 5) {
            party.state.available && host.presentedViewController?.viewIfLoaded?.window != nil
                && host.presentedViewController?.isBeingPresented == false
        }
        let sheet = try XCTUnwrap(host.presentedViewController)
        XCTAssertTrue(player.owner.plays.isEmpty)
        party.edit("ABC 234")
        party.join()
        try await playerEventually("The browser did not hand off to the player", seconds: 5) {
            host.presentedViewController !== sheet && host.presentedViewController?.viewIfLoaded?.window != nil
                && host.presentedViewController?.isBeingPresented == false && !player.owner.plays.isEmpty
        }
        let cover = try XCTUnwrap(host.presentedViewController)
        XCTAssertTrue(party.controlling)
        XCTAssertTrue(try XCTUnwrap(player.owner.plays.first).startPaused)
        XCTAssertEqual(player.owner.plays.map(\.startMS), [12_500])
        party.open()
        try await playerEventually("The player did not present the roster", seconds: 5) {
            cover.presentedViewController?.viewIfLoaded?.window != nil && cover.presentedViewController?.isBeingPresented == false
        }
        party.dismiss()
        try await playerEventually("The roster did not dismiss", seconds: 5) { cover.presentedViewController == nil }
        XCTAssertTrue(host.presentedViewController === cover)
        XCTAssertTrue(party.controlling)
        XCTAssertEqual(player.owner.plays.count, 1)
    }
    #endif

    @MainActor
    func testCodeJoinInstallsExactFilePausedAndFollowsRoomAuthorityUntilLeave() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        let party = try await join(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset() }
        XCTAssertTrue(player.owner.plays.isEmpty, "wait for the sheet to finish dismissing")
        party.didDismiss()
        try await playerEventually { player.owner.plays.count == 1 }
        let request = try XCTUnwrap(player.owner.plays.first)
        XCTAssertTrue(request.startPaused)
        XCTAssertEqual(request.startMS, 12_500)
        XCTAssertEqual(request.file.uuidString.lowercased(), PlayerHarness.file)
        XCTAssertEqual(player.layers.started, [PlayerHarness.caller])
        player.controller.seek(to: 36)
        XCTAssertTrue(party.showing)
        XCTAssertTrue(player.owner.seeks.isEmpty)
        try peer.respond(["Party": ["Changed": ["snapshot": peer.snapshot(2, shared: true)]]])
        try await playerEventually { party.canControl }
        player.controller.seek(to: 27.5)
        try await playerEventually { !peer.controls.isEmpty }
        XCTAssertEqual(peer.controls, [.control(room: peer.room, revision: 2,
                                                action: .seek(item: PlayerHarness.item, us: 27_500_000))])
        XCTAssertTrue(player.owner.seeks.isEmpty)
        party.leave()
        player.controller.seek(to: 15)
        XCTAssertEqual(player.owner.seeks, [15])
        XCTAssertFalse(party.controlling)
    }

    @MainActor
    func testWrongEditionAndLateSheetDismissalCannotReplacePlayback() async throws {
        let player = PlayerHarness()
        let wrong = try await join(player, peer: Peer(), file: LibraryFixtures.id(201))
        wrong.didDismiss()
        XCTAssertNil(wrong.room)
        XCTAssertTrue(player.owner.plays.isEmpty)
        wrong.reset()
        let delayed = try await join(player, peer: Peer(), file: PlayerHarness.file)
        defer { delayed.reset() }
        player.controller.play(PlayerHarness.request(start: .at(seconds: 3)))
        delayed.didDismiss()
        try await playerEventually { !player.owner.plays.isEmpty }
        XCTAssertEqual(player.owner.plays.map(\.startMS), [3_000])
        XCTAssertFalse(delayed.controlling)
    }
}
