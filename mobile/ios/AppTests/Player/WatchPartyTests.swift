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
        var continuous = false
        var devices = false
        var channels = false
        var privateChannel = false
        var playlists = false
        var frames: [ClientFrame] = []
        var playing = false
        private(set) var lastPing: UInt64?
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
                XCTAssertEqual(hello.partyVersion, groupControllerProtocol())
                XCTAssertNil(hello.state.session)
                let key = CorpusSession.identity()
                try respond(["Welcome": ["you": ["account_id": key.account, "client_device_id": key.deviceID.uuidString],
                                         "boot_id": boot, "party_version": playlists ? 7 : privateChannel ? 6 : (channels ? 5 : (devices ? 3 : (continuous ? 2 : 1))), "server_us": 1_000_000]])
            case .ping(let sent, _):
                try respond(["Pong": ["c0": sent, "s1": sent, "s2": sent]])
                lastPing = sent
            case .intent(let request, .party(.watching(_, _, true))):
                try respond(["Party": ["Watching": ["request": request]]])
            case .intent(let request, .party(.watchChannel(let channel, let alone))):
                if playlists && !alone {
                    let value = playlistState(1, station: channel)
                    try respond(["Party": ["Joined": ["request": request, "snapshot": value]]])
                } else if alone {
                    try respond(["Party": ["ChannelReady": ["request": request, "channel": channel, "publish": false, "idle": true] as [String: Any]]])
                } else {
                    let value = channelState(1, channel: channel, occurrence: 72)
                    try respond(["Party": ["Joined": ["request": request, "snapshot": value]]])
                }
            case .intent(let request, .party(.open)):
                try respond(["Party": ["Joined": ["request": request, "snapshot": continuousState(1, occurrence: nil)]]])
            case .intent(let request, .party(.create)):
                try respond(["Party": ["Joined": ["request": request, "snapshot": snapshot(1, shared: true)]]])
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
                                 "rate_ppm": playing ? 1_000_000 : 0] as [String: Any],
                    "revision": revision, "sequence": revision]
        }

        func channelState(_ revision: Int, channel: String, occurrence: Int) -> [String: Any] {
            var value = snapshot(revision, shared: privateChannel)
            let link: [String: Any] = ["channel": channel, "previous": false, "next": privateChannel, "next_turn": privateChannel]
            value["programme"] = ["occurrence": LibraryFixtures.id(occurrence), "channel": "Late show", "live": link,
                                  "queue": [], "queue_revision": 1, "blocked": false] as [String: Any]
            return value
        }

        func playlistState(_ revision: Int, station: String) -> [String: Any] {
            var value = snapshot(revision, shared: true)
            value["media"] = ["item": PlayerHarness.item, "file": "00000000-0000-5000-8000-000000000052",
                              "episode": false, "title": "Audio check", "duration_us": 60_000_000] as [String: Any]
            let playlist: [String: Any] = [
                "library": LibraryFixtures.id(81), "entry": LibraryFixtures.id(82),
                "rendition": LibraryFixtures.id(83), "individual": false, "record_listens": true
            ]
            let link: [String: Any] = ["channel": station, "previous": false, "next": true, "playlist": playlist]
            value["programme"] = ["occurrence": LibraryFixtures.id(72), "channel": "Playback checks", "live": link,
                                  "queue": [], "queue_revision": 1, "blocked": false] as [String: Any]
            return value
        }

        func continuousState(_ revision: Int, occurrence: Int?) -> [String: Any] {
            var value = snapshot(revision, shared: true)
            value["members"] = [
                ["id": LibraryFixtures.id(41), "name": "Host", "platform": "iPhone",
                 "health": occurrence == nil ? "Browsing" : "Loading",
                 "host": true, "can_host": true, "yours": true] as [String: Any]
            ]
            value["code"] = "ABC234"
            var programme: [String: Any] = [
                "queue_revision": 1, "blocked": false,
                "queue": [["id": LibraryFixtures.id(8), "title": "Highlights", "channel": true] as [String: Any]]
            ]
            if let occurrence {
                programme["occurrence"] = LibraryFixtures.id(occurrence)
                programme["channel"] = "Late show"
            } else {
                value["media"] = nil
            }
            value["programme"] = programme
            return value
        }

        func change(_ revision: Int, occurrence: Int?) throws {
            try respond(["Party": ["Changed": ["snapshot": continuousState(revision, occurrence: occurrence)]]])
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
    private func makeParty(_ harness: PlayerHarness, peer: Peer, file: String,
                           now: @escaping @MainActor () -> UInt64 = { 1_000_000 }) -> WatchParty {
        let episode = DetailEpisode(id: PlayerHarness.item, library: CorpusSession.shows,
                                    series: LibraryFixtures.id(39), seasonNumber: 1, episodeNumber: 3,
                                    title: "Episode", file: DetailPlaybackFile(id: file, fileName: "episode.mp4"))
        let records = FakeDetailRecords([.loaded(.episode(episode, series: nil, siblings: []), freshness: .fresh)])
        let link = WatchPartyLink(now: now, identity: { CorpusSession.identity() }, dial: { request in
            XCTAssertEqual(request.path, "/api/v1/remote")
            XCTAssertEqual(request.maximumMessageBytes, Int(remoteMessageLimit()))
            return peer
        })
        let party = WatchParty(player: harness.controller, records: records, link: link, now: now,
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
    @MainActor
    func testTheSheetStandsOnTheGroundsOfTheLook() async throws {
        let player = PlayerHarness()
        let party = makeParty(player, peer: Peer(), file: PlayerHarness.file)
        let screen = LookScreen(Color.black.watchPartySheet(party, player: false))
        defer {
            party.reset()
            player.controller.close()
            screen.close()
        }
        party.open()
        await screen.settle(1.2)
        await screen.checkGrounds("Watch party", hasWhite: true)
    }

    /// A player covers the page together with the notice on it.
    @MainActor
    func testAPlayerInFrontOfThePageSaysThatTheServerRestarts() async throws {
        let player = PlayerHarness()
        let party = makeParty(player, peer: Peer(), file: PlayerHarness.file)
        let screen = LookScreen(Color.black
            .fullScreenCover(isPresented: .constant(true)) { Color.black.ignoresSafeArea().restartNotice() }
            .environment(party))
        defer {
            party.reset()
            player.controller.close()
            screen.close()
        }
        await screen.settle(1.2)
        let quiet = await screen.still()
        party.restart.pace.short = .zero
        party.restart.begun()
        party.restart.playback(stands: true, waits: false)
        try await playerEventually { party.restart.words != nil }
        let told = await screen.still()
        XCTAssertNotNil(told.difference(from: quiet), "the player says nothing")
        party.restart.forget()
        let after = await screen.still()
        XCTAssertNil(after.difference(from: quiet))
    }

    /// The inset list can hide the titles and give two adjacent buttons very
    /// different heights. Check the displayed touch targets in that context.
    @MainActor
    func testDeviceActionsShareARowOnSmallPhonesAndStackAtLargeText() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        func frames(at size: UIContentSizeCategory) async throws -> (CGRect, CGRect) {
            var add = CGRect.zero
            var move = CGRect.zero
            let window = UIWindow(windowScene: scene)
            window.frame = CGRect(x: 0, y: 0, width: 320, height: 568)
            window.traitOverrides.preferredContentSizeCategory = size
            let host = UIHostingController(rootView: List {
                PlaybackActions(indent: 56) {
                    Button {} label: { PlaybackLabel(title: "Add", icon: "plus.circle") }
                        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { add = $0 }
                    Button {} label: { PlaybackLabel(title: "Move", icon: "arrow.right") }
                        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { move = $0 }
                }
            }.listStyle(.insetGrouped))
            window.rootViewController = host
            window.isHidden = false
            defer { window.isHidden = true }
            host.view.layoutIfNeeded()
            try await playerEventually { !add.isEmpty && !move.isEmpty }
            return (add, move)
        }

        let (add, move) = try await frames(at: .large)
        XCTAssertFalse(add.intersects(move))
        XCTAssertEqual(add.midY, move.midY, accuracy: 1)
        XCTAssertEqual(add.height, move.height, accuracy: 1)
        XCTAssertGreaterThanOrEqual(add.height, 44)
        XCTAssertGreaterThan(min(add.width, move.width), add.height)

        let (largeAdd, largeMove) = try await frames(at: .accessibilityExtraExtraExtraLarge)
        XCTAssertLessThanOrEqual(largeAdd.maxY, largeMove.minY)
        XCTAssertGreaterThan(largeAdd.width, add.width)
        XCTAssertGreaterThan(largeMove.width, move.width)
    }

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
        party.openDevices()
        try await playerEventually("The device sheet did not appear", seconds: 5) {
            party.state.available && host.presentedViewController?.viewIfLoaded?.window != nil
                && host.presentedViewController?.isBeingPresented == false
        }
        let sheet = try XCTUnwrap(host.presentedViewController)
        XCTAssertTrue(party.devicesOpen)
        party.open()
        await Task.yield()
        XCTAssertFalse(party.devicesOpen)
        XCTAssertTrue(host.presentedViewController === sheet)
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
    func testChannelStartsAtTheHostClockWithoutOpeningTheCodeSheetOrClaimingTheLocalChannel() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.channels = true
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset() }
        let channel = LibraryFixtures.id(71)
        XCTAssertTrue(party.tune(channel, alone: false, from: PlayerHarness.caller) { _ in
            XCTFail("Joining should keep the personal channel session untouched")
            return false
        })
        try await playerEventually { player.owner.plays.count == 1 }
        let request = try XCTUnwrap(player.owner.plays.first)
        XCTAssertEqual(request.startMS, 12_500)
        XCTAssertEqual(request.channelOccurrence, UUID(uuidString: LibraryFixtures.id(72)))
        XCTAssertNil(request.channelLaunchID)
        XCTAssertFalse(party.showing)
        XCTAssertFalse(party.canControl)
        XCTAssertEqual(party.room?.programme?.live?.channel, channel)
        XCTAssertFalse(party.hasQueue)
        party.find(.channels)
        XCTAssertEqual(party.panel, .people)
        XCTAssertFalse(party.state.searching)
        party.browse()
        XCTAssertNil(party.room)
    }

    @MainActor
    func testPrivateChannelSupportsDeviceRoutingAndTurnChangesFromTheSecondScreen() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.privateChannel = true
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset() }
        XCTAssertTrue(party.tune(LibraryFixtures.id(71), alone: false, from: PlayerHarness.caller) { _ in
            XCTFail("A seated viewer must not claim another local player")
            return false
        })
        try await playerEventually { player.owner.plays.count == 1 }
        XCTAssertTrue(party.canControl)
        let you = try XCTUnwrap(party.you)
        let play = LibraryFixtures.id(72)
        func screen(_ name: String, seat: Int? = nil, version: Int = 6) -> [String: Any] {
            let local = seat == 41
            var routing: [String: Any] = ["supported": true, "version": version]
            if let seat {
                routing["group"] = ["room": peer.room, "member": LibraryFixtures.id(seat), "occurrence": play,
                                    "host": !local, "health": "Ready", "playing": false, "screens": 2,
                                    "removable": true, "required_version": 6] as [String: Any]
            }
            return ["key": ["account_id": you.accountId, "client_device_id": local ? you.clientDeviceId : UUID().uuidString],
                    "caps": ["video": true, "audio": false],
                    "state": ["name": name, "volume_ppm": 500_000, "background": false, "accepts_remote_start": !local] as [String: Any],
                    "presence": "Online", "platform": local ? "ios" : "android-tv", "routing": routing]
        }
        let roster = [screen("Phone", seat: 41), screen("Host", seat: 40), screen("TV"), screen("Older", version: 5)]
        try peer.respond(["Roster": ["boot_id": peer.boot, "rev": 1, "devices": roster] as [String: Any]])
        try await playerEventually { party.screens.count == 4 }
        let target = try XCTUnwrap(party.screens.first { $0.name == "TV" })
        let host = try XCTUnwrap(party.screens.first { $0.name == "Host" })
        let older = try XCTUnwrap(party.screens.first { $0.name == "Older" })
        XCTAssertEqual(target.actions.add?.action, .add)
        XCTAssertEqual(target.actions.moveGroup?.action, .move)
        XCTAssertEqual(host.actions.remove?.action, .remove)
        XCTAssertNil(older.actions.add)
        XCTAssertNil(older.actions.moveGroup)
        party.nextTurn()
        try await playerEventually {
            peer.frames.contains {
                if case let .intent(_, .party(.nextTurn(room, occurrence, revision))) = $0 {
                    return room == peer.room && occurrence == play && revision == 1
                }
                return false
            }
        }
    }

    @MainActor
    func testPrivateChannelWaitsForTheRoomBetweenEpisodes() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.privateChannel = true
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset(); player.controller.close() }
        let channel = LibraryFixtures.id(71)
        XCTAssertTrue(party.tune(channel, alone: false, from: PlayerHarness.caller) { _ in
            XCTFail("The room provides the programme")
            return false
        })
        try await playerEventually { player.owner.plays.count == 1 && party.controlling }
        XCTAssertFalse(player.controller.solo)
        player.owner.phase = .ended
        try await playerEventually {
            peer.frames.contains {
                if case let .intent(_, .party(.finished(room, play, 1))) = $0 {
                    return room == peer.room && play == LibraryFixtures.id(72)
                }
                return false
            }
        }
        XCTAssertNil(player.controller.cut.stage)
        XCTAssertFalse(player.owner.watchesPictures)
        XCTAssertEqual(player.owner.plays.count, 1)
        XCTAssertEqual(party.room?.room, peer.room)

        // A recurring title gets a new delivery, even for the same file.
        let next = peer.channelState(2, channel: channel, occurrence: 73)
        try peer.respond(["Party": ["Changed": ["snapshot": next]]])
        try await playerEventually { player.owner.plays.count == 2 && party.controlling }
        XCTAssertEqual(player.owner.plays.last?.channelOccurrence, UUID(uuidString: LibraryFixtures.id(73)))
        XCTAssertNil(player.controller.cut.stage)
    }

    @MainActor
    func testPlaylistTrackChangeRequiresTheCurrentConfirmation() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.playlists = true
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        party.catalogStore = store
        defer {
            party.reset()
            withExtendedLifetime(store) {}
        }
        // Keep the cover transition pending. No physical output is needed
        // to check the command that leaves the phone.
        let station = LibraryFixtures.id(71)
        XCTAssertFalse(party.state.available)
        XCTAssertTrue(party.tunePlaylist(station, kbps: nil, leveling: 0))
        XCTAssertEqual(party.connectingMusic?.label, "Joining playlist…")
        XCTAssertFalse(party.checkingChannel)
        party.cancelMusicCheck(UUID())
        XCTAssertTrue(party.state.joining)
        party.open()
        try await playerEventually { party.canControl && !party.showing && !party.checking }
        XCTAssertTrue(party.directsPlaylist)
        XCTAssertFalse(party.hasQueue)
        func steps() -> [UInt64] {
            peer.frames.compactMap { frame in
                if case .intent(_, .party(.channelStep(let id, let occurrence, let revision, false))) = frame {
                    XCTAssertEqual(id, peer.room)
                    XCTAssertEqual(occurrence, LibraryFixtures.id(72))
                    return revision
                }
                return nil
            }
        }
        party.channelStep(previous: false)
        let stale = try XCTUnwrap(party.playlistDecision?.id)
        XCTAssertTrue(steps().isEmpty)
        try peer.respond(["Party": ["Changed": ["snapshot": peer.playlistState(2, station: station)]]])
        try await playerEventually { party.room?.revision == 2 }
        party.confirmTrackChange(stale)
        XCTAssertNil(party.playlistDecision)
        XCTAssertTrue(steps().isEmpty)
        party.channelStep(previous: false)
        party.back()
        XCTAssertNil(party.playlistDecision)
        party.channelStep(previous: false)
        let current = try XCTUnwrap(party.playlistDecision?.id)
        party.confirmTrackChange(stale)
        XCTAssertEqual(party.playlistDecision?.id, current)
        party.confirmTrackChange(current)
        party.confirmTrackChange(current)
        try await playerEventually { !steps().isEmpty }
        XCTAssertEqual(steps(), [2])
        XCTAssertTrue(player.owner.plays.isEmpty)
    }

    @MainActor
    func testSeparateChannelPlaybackWaitsForAdmissionAndStartsTheLocalPlayerJustOnce() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.channels = true
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset() }
        var starts = 0
        XCTAssertTrue(party.tune(LibraryFixtures.id(71), alone: true, from: PlayerHarness.caller) { idle in
            XCTAssertTrue(idle)
            starts += 1
            return true
        })
        XCTAssertEqual(starts, 0)
        try await playerEventually { starts == 1 }
        XCTAssertNil(party.room)
        XCTAssertNil(party.state.publishing)
        XCTAssertTrue(player.owner.plays.isEmpty)
    }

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
        player.owner.position = PlaybackPosition(seconds: 3, duration: 60, playing: false)
        player.controller.skip(by: 30)
        try await playerEventually { peer.controls.count == 2 }
        XCTAssertEqual(peer.controls.last, .control(room: peer.room, revision: 2,
                                                   action: .seek(item: PlayerHarness.item, us: 42_500_000)))
        XCTAssertTrue(player.owner.seeks.isEmpty)
        party.leave()
        player.controller.seek(to: 15)
        XCTAssertEqual(player.owner.seeks, [15])
        XCTAssertFalse(party.controlling)
    }

    /// Another cut would put this screen out of step with the others.
    @MainActor
    func testNobodyIsAskedForASourceInARoom() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        player.owner.film = SourceSample.film
        XCTAssertEqual(player.controller.film?.sources, SourceSample.all)
        let party = try await join(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset() }
        party.didDismiss()
        try await playerEventually { player.owner.plays.count == 1 }
        XCTAssertTrue(player.owner.plays[0].together, "not even a choice from before counts here")
        player.owner.phase = .paused
        try await playerEventually { player.controller.status == .paused }
        XCTAssertNotNil(player.controller.film)
        XCTAssertEqual(player.controller.film?.sources, [])
        try await player.controller.chooseSource(SourceSample.bob.file, generation: player.controller.playbackGeneration)
        XCTAssertTrue(player.owner.chosenSources.isEmpty)
        XCTAssertEqual(player.owner.together, [])
        party.leave()
        try await playerEventually("alone again") { player.controller.film?.sources == SourceSample.all }
        try await playerEventually { player.owner.together == [false] }
    }

    @MainActor
    func testARoomThatBeginsAroundAFilmNeedsTheCutThatEverybodyHas() async throws {
        let player = PlayerHarness()
        let party = makeParty(player, peer: Peer(), file: PlayerHarness.file)
        defer { party.reset(); player.controller.close() }
        player.controller.play(PlayerHarness.request(start: .fromBeginning))
        try await playerEventually { player.owner.plays.count == 1 }
        XCTAssertFalse(player.owner.plays[0].together)
        player.owner.position = PlaybackPosition(seconds: 12.5, duration: 60, playing: false)
        player.owner.phase = .paused
        try await playerEventually { player.controller.status == .paused }
        XCTAssertEqual(player.owner.together, [])
        party.open()
        try await playerEventually { party.state.available }
        party.start()
        try await playerEventually("the owner hears of it") { party.room != nil && player.owner.together == [true] }
        XCTAssertEqual(player.owner.plays.count, 1, "the film goes on until there is another cut")
        party.leave()
        try await playerEventually { player.owner.together == [true, false] }
        XCTAssertEqual(player.owner.plays.count, 1)
    }

    @MainActor
    func testBrowseReturnReplayAndExplicitStopPreserveTheSeatAndQueue() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.continuous = true
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset(); player.controller.close() }
        party.open()
        try await playerEventually { party.state.continuous }
        party.start()
        try await playerEventually { party.room != nil }
        XCTAssertNil(party.room?.media)
        party.dismiss()
        player.controller.play(PlayerHarness.request())
        guard case .choice(let offered) = party.panel else { return XCTFail("Detail Play bypassed the party") }
        XCTAssertEqual(offered.title, "In Perpetuity")
        XCTAssertTrue(player.owner.plays.isEmpty)
        party.dismiss()

        try peer.change(2, occurrence: 101)
        try await playerEventually { player.owner.plays.count == 1 }
        XCTAssertEqual(party.room?.programme?.channel, "Late show")
        XCTAssertTrue(party.hasQueue)
        player.controller.close()
        XCTAssertTrue(party.state.browsing)
        XCTAssertFalse(player.controller.presented)
        try peer.change(3, occurrence: 101)
        try await playerEventually { party.room?.revision == 3 }
        XCTAssertEqual(player.owner.plays.count, 1)
        XCTAssertEqual(party.room?.code, "ABC234")

        party.open()
        party.watch()
        try await playerEventually { !party.showing }
        party.didDismiss()
        try await playerEventually { player.owner.plays.count == 2 }
        try peer.change(4, occurrence: 102)
        try await playerEventually { player.owner.plays.count == 3 }
        XCTAssertTrue(player.owner.plays.allSatisfy(\.startPaused))
        XCTAssertEqual(player.owner.stops, 2)

        party.stopForEveryone()
        try await playerEventually {
            peer.frames.contains { if case .intent(_, .party(.stop(let room, 4))) = $0 { return room == peer.room }; return false }
        }
        try peer.change(5, occurrence: nil)
        try await playerEventually { !player.controller.presented }
        party.playerDismissed()
        XCTAssertTrue(party.showing)
        XCTAssertEqual(party.room?.programme?.queue.first?.title, "Highlights")
        XCTAssertFalse(peer.frames.contains { if case .intent(_, .party(.leave)) = $0 { return true }; return false })
        try peer.change(6, occurrence: 103)
        try await playerEventually { !party.showing }
        try peer.change(7, occurrence: nil)
        try await playerEventually { party.room?.revision == 7 }
        party.didDismiss()
        XCTAssertEqual(player.owner.plays.count, 3, "a late dismissal must not launch a stopped occurrence")

        party.dismiss()
        try peer.change(8, occurrence: 104)
        try await playerEventually { player.owner.plays.count == 4 }
        player.owner.phase = .ended
        try await playerEventually {
            peer.frames.contains { if case .intent(_, .party(.finished(_, let occurrence, 8))) = $0 {
                return occurrence == LibraryFixtures.id(104)
            }; return false }
        }
        XCTAssertEqual(party.room?.room, peer.room)
        XCTAssertFalse(player.controller.presented, "the room says what comes next")
        XCTAssertNil(player.controller.cut.stage)
        XCTAssertFalse(player.owner.watchesPictures)
        XCTAssertEqual(player.owner.plays.count, 4)
    }

    /// The page after an episode belongs to one phone. A room that it joins there brings its own title.
    @MainActor
    func testJoiningARoomFromThePageAfterAnEpisodeLeavesThatPage() async throws {
        let player = try await PlayerHarness.playing(autoplay: false)
        let peer = Peer()
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset(); player.controller.close() }
        try await player.watch(0...28)
        try await player.end()
        try await playerEventually { player.controller.cut.stage == .between }
        XCTAssertFalse(player.controller.cut.moments.isEmpty)
        party.open()
        try await playerEventually { party.state.available }
        XCTAssertFalse(party.canHost, "nothing plays that a room could begin with")
        party.edit("abc 234")
        party.join()
        try await playerEventually { party.room != nil }
        XCTAssertFalse(player.controller.solo)
        party.didDismiss()
        try await playerEventually { player.owner.plays.count == 2 }
        XCTAssertEqual(player.owner.plays.last?.startPaused, true)
        XCTAssertEqual(player.owner.plays.last?.startMS, 12_500)
        XCTAssertNil(player.controller.cut.stage)
        XCTAssertNil(player.controller.cut.ending)
        player.owner.position = PlaybackPosition(seconds: 12.5, duration: 60, playing: false)
        player.owner.phase = .paused
        try await playerEventually { player.controller.status == .paused }
        XCTAssertFalse(player.owner.watchesPictures, "a room has its own way to look back")
        XCTAssertFalse(player.controller.cut.canGoBack)
        XCTAssertFalse(player.controller.cut.canStopHere)
    }

    @MainActor
    func testLocalClockRecoversAudiblyAndKeepsPlayingThroughLinkLoss() async throws {
        let harness = PlayerHarness()
        let peer = Peer()
        peer.playing = true
        var time: UInt64 = 1_000_000
        let party = makeParty(harness, peer: peer, file: PlayerHarness.file, now: { time })
        defer { party.reset() }
        party.open()
        try await playerEventually { party.state.available }
        party.edit("ABC234")
        party.join()
        try await playerEventually { !party.checking && !party.showing }
        party.didDismiss()
        let owner = harness.owner
        try await playerEventually { owner.plays.count == 1 }
        owner.engine = .local
        owner.phase = .playing
        owner.rate = 1.25
        let before = owner.player.volume
        var position = 12_420_000.0 // 80 ms behind the moving room
        var fastest: Float = 1
        var minimumGain: Float = 1
        for tick in 0..<200 {
            if tick % 2 == 0 {
                owner.localClock = LocalPlaybackClock(observedUS: time, positionUS: UInt64(position),
                                                     playing: true, rate: Double(owner.rate))
            }
            party.tick()
            // Advance the socket alongside the decoder. Otherwise the
            // synchronous clock loop starves the reader and fakes link loss.
            if tick % 40 == 0 {
                try await playerEventually("missing heartbeat") { peer.lastPing == time }
            }
            if fastest == 1 && owner.rate > 1 { party.resync() }
            fastest = max(fastest, owner.rate)
            minimumGain = min(minimumGain, owner.gain)
            position += Double(owner.rate) * 25_000
            time += 25_000
        }
        XCTAssertGreaterThan(fastest, 1)
        XCTAssertLessThanOrEqual(fastest, 1.03)
        XCTAssertEqual(minimumGain, 1, "restarting a gentle correction must stay audible")
        XCTAssertEqual(owner.rate, 1)
        XCTAssertEqual(position, 17_500_000, accuracy: 15_000)
        XCTAssertTrue(owner.seeks.isEmpty)
        XCTAssertEqual(owner.gain, 1)
        // No decoder event during a stall. Re-dating the same position
        // would turn that stationary clock into spurious seek requests.
        for _ in 0..<40 { party.tick(); time += 25_000 }
        XCTAssertTrue(owner.seeks.isEmpty)
        // A moving clock far behind the room should get a single catch-up
        // after sustained travel, without muting or stopping this player.
        let recovery = time
        let pauses = owner.pauses
        for _ in 0..<80 {
            owner.localClock = LocalPlaybackClock(observedUS: time, positionUS: time + 2_000_000,
                                                 playing: true, rate: 1)
            party.tick()
            XCTAssertEqual(owner.pauses, pauses)
            XCTAssertEqual(owner.gain, 1)
            if !owner.seeks.isEmpty { break }
            time += 50_000
        }
        XCTAssertGreaterThanOrEqual(time - recovery, 3_000_000)
        XCTAssertFalse(party.state.reconnecting)
        XCTAssertEqual(owner.seeks.count, 1)
        XCTAssertEqual(owner.player.volume, before, "local alignment must not touch the idle AVPlayer")
        peer.close()
        try await playerEventually { party.state.reconnecting }
        XCTAssertEqual(owner.pauses, pauses)
        XCTAssertEqual(owner.rate, 1)
        XCTAssertEqual(owner.gain, 1)
        party.leave()
        XCTAssertEqual(owner.rate, 1.25)
        XCTAssertEqual(owner.gain, 1)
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
    @MainActor
    func testMovingAnotherScreenKeepsThisPhonesSeatAndExcludesOtherRooms() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.devices = true
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset() }
        party.open()
        try await playerEventually { party.state.continuous }
        party.start()
        try await playerEventually { party.room != nil }
        let you = try XCTUnwrap(party.you)
        func screen(_ name: String, room: String?, local: Bool = false) -> [String: Any] {
            var routing: [String: Any] = ["supported": true]
            if let room {
                routing["group"] = ["room": room, "member": UUID().uuidString, "host": local,
                                    "health": "Browsing", "playing": false, "screens": 2, "removable": true] as [String: Any]
            }
            return ["key": ["account_id": you.accountId, "client_device_id": local ? you.clientDeviceId : UUID().uuidString],
                    "caps": ["video": true, "audio": false],
                    "state": ["name": name, "volume_ppm": 500_000, "background": false, "accepts_remote_start": !local] as [String: Any],
                    "presence": "Online", "platform": local ? "ios" : "android-tv", "routing": routing]
        }
        let screens = [screen("Phone", room: peer.room, local: true), screen("Bedroom", room: peer.room),
                       screen("Office", room: UUID().uuidString), screen("Living room", room: nil)]
        try peer.respond(["Roster": ["boot_id": peer.boot, "rev": 1, "devices": screens] as [String: Any]])
        try await playerEventually { party.screens.count == 4 }
        party.openDevices()
        let office = try XCTUnwrap(party.screens.first { $0.name == "Office" })
        XCTAssertFalse(party.canSelect(office))
        party.select(office)
        XCTAssertEqual(party.source?.key, you)
        let bedroom = try XCTUnwrap(party.screens.first { $0.name == "Bedroom" })
        party.select(bedroom)
        let target = try XCTUnwrap(party.screens.first { $0.name == "Living room" })
        let move = try XCTUnwrap(target.actions.moveGroup)
        XCTAssertEqual(move.from, bedroom.device.key)
        party.routeDevice(target, move)
        var moveID: String? {
            for case let .intent(id, .party(.route(route))) in peer.frames where route == move { return id }
            return nil
        }
        try await playerEventually { party.state.routing == move && moveID != nil }
        try peer.respond(["Party": ["Routed": ["request": try XCTUnwrap(moveID)]]])
        var moved = screens
        moved[1]["routing"] = ["supported": true]
        moved[3]["routing"] = screen("Living room", room: peer.room)["routing"]
        try peer.respond(["Roster": ["boot_id": peer.boot, "rev": 2, "devices": moved] as [String: Any]])
        try await playerEventually { party.state.routing == nil && party.source?.key == target.device.key }
        XCTAssertEqual(party.room?.room, peer.room)
        XCTAssertTrue(player.owner.plays.isEmpty)
    }

    @MainActor
    func testDevicePickerOnlyAdmitsAnInvitationForTheCurrentLocalPress() async throws {
        let player = PlayerHarness()
        let peer = Peer()
        peer.devices = true
        let party = makeParty(player, peer: peer, file: PlayerHarness.file)
        defer { party.reset() }
        party.openDevices()
        try await playerEventually { party.state.available }
        let you = try XCTUnwrap(party.you)
        let tv = UUID().uuidString.lowercased()
        func device(_ id: String, _ name: String, session: [String: Any]?) -> [String: Any] {
            var state: [String: Any] = ["name": name, "volume_ppm": 500_000,
                                        "background": false, "accepts_remote_start": id == tv]
            state["session"] = session
            return ["key": ["account_id": you.accountId, "client_device_id": id],
                    "caps": ["video": true, "audio": false], "state": state,
                    "presence": "Online", "platform": id == tv ? "android-tv" : "ios",
                    "routing": ["supported": true]]
        }
        let active: [String: Any] = [
            "id": UUID().uuidString, "owner_rev": 1, "rendering": "Playing",
            "item": ["id": PlayerHarness.item, "kind": "Video"],
            "timeline": ["clock_id": peer.boot, "anchor_us": 0, "position_us": 100, "rate_ppm": 1_000_000] as [String: Any]
        ]
        let devices = [device(you.clientDeviceId, "Phone", session: nil), device(tv, "Living room", session: active)]
        try peer.respond(["Roster": ["boot_id": peer.boot, "rev": 1, "devices": devices] as [String: Any]])
        try await playerEventually { party.screens.count == 2 }
        let here = try XCTUnwrap(party.screens.first(where: { $0.device.key == you }))
        XCTAssertNil(here.actions.transfer, "The phone has no externally launchable output")
        XCTAssertEqual(here.actions.moveGroup?.action, .move)
        let add = try XCTUnwrap(here.actions.add)
        XCTAssertEqual(add.from.clientDeviceId, tv)
        let ticket = UUID().uuidString.lowercased()
        func prepare(_ request: String) throws {
            let prompt: [String: Any] = ["ticket": ticket, "local_request": request, "hosting": false]
            try peer.respond(["Party": ["PrepareDevice": ["prompt": prompt]]])
        }
        try prepare(UUID().uuidString)
        try await playerEventually {
            peer.frames.contains {
                if case .intent(_, .party(.declineDevice)) = $0 { return true }
                return false
            }
        }
        XCTAssertFalse(party.state.joining)
        XCTAssertTrue(player.controller.acceptsCatalogStart)
        XCTAssertTrue(player.controller.solo)
        party.routeDevice(here, add)
        XCTAssertFalse(player.controller.acceptsCatalogStart, "Keep this output reserved before the device prompt arrives")
        XCTAssertFalse(player.controller.solo, "No episode begins by itself while another title is on its way here")
        var request: String? {
            for case let .intent(id, .party(.route(route))) in peer.frames where route == add { return id }
            return nil
        }
        try await playerEventually { request != nil }
        try prepare(try XCTUnwrap(request))
        try await playerEventually { party.state.joining }
        XCTAssertEqual(party.state.routing, add)
        XCTAssertTrue(player.owner.plays.isEmpty, "Do not start playback before the server grants this exact file")
    }
}
