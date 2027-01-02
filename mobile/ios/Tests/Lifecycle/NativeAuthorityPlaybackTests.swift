#if os(iOS)
import AVFoundation
import Foundation
import FerrexPresentationCore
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

    func testCatalogCommandsEndWithTheResourceLeaseAndCannotCrossAnAccountSwitch() async throws {
        let (owner, fixture) = try await signedInOwner(nil)
        defer { owner.stop() }
        let alice = try XCTUnwrap(owner.session.state.identity)
        let player = AVPlayer()
        var commands = [NativeMediaSession.Command]()
        let output = NativeMediaSession(player: player, command: { commands.append($0) }, observation: { _ in })
        let other = NativeMediaSession(player: AVPlayer(), command: { _ in }, observation: { _ in })
        func deadline() -> UInt64 { HostClock.sample().continuousUS + 5_000_000 }

        XCTAssertThrowsError(try owner.bindCatalogMedia(output, for: alice, until: 0, video: true))
        try owner.bindCatalogMedia(output, for: alice, until: deadline(), video: true)
        XCTAssertThrowsError(try owner.bindCatalogMedia(other, for: alice, until: deadline(), video: true))
        player.replaceCurrentItem(with: AVPlayerItem(asset: AVMutableComposition()))
        output.perform(.pause)
        output.perform(.seek(seconds: 3))
        output.perform(.play)
        XCTAssertEqual(commands, [.pause, .seek(seconds: 3), .play])

        // Shorten the resource lease while the login is still valid. A local
        // pause cannot keep a buffered frame or authorize a later command.
        try owner.bindCatalogMedia(output, for: alice, until: HostClock.sample().continuousUS + 150_000, video: true)
        try await eventually { player.currentItem == nil }
        output.perform(.play)
        XCTAssertEqual(commands.count, 3)
        XCTAssertTrue(owner.canBrowse)
        owner.endCatalogMedia(output)

        try owner.bindCatalogMedia(output, for: alice, until: deadline(), video: false)
        XCTAssertTrue(output.audioOnly)
        player.replaceCurrentItem(with: AVPlayerItem(asset: AVMutableComposition()))
        try await signIn(owner, as: "bob")
        XCTAssertNil(player.currentItem)
        output.perform(.play)
        XCTAssertEqual(commands.count, 3)
        XCTAssertThrowsError(try owner.bindCatalogMedia(output, for: alice, until: deadline(), video: false))
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
        XCTAssertEqual(fixture.tickets, 0)
    }

    func testRefusedActivationDoesNotSaveTheUnplayedResumeSeek() async throws {
        // A 45 s checkpoint here would be a resumable position on next open.
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let audio = RefusingPlaybackAudio()
        let (owner, fixture) = try await signedInOwner(origin, audio: audio)
        defer { owner.stop() }
        let item = try await chosenItem(owner)
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: item.id, authority: identity.authority, startMS: 45_000))
        XCTAssertEqual(owner.playback.sound?.session, .activationFailed)
        XCTAssertEqual(owner.player.currentTime().seconds, 45, accuracy: 0.25)
        owner.pause()
        owner.resume() // the session is still refusing activation
        XCTAssertEqual(owner.playback.phase, .paused)
        owner.stopPlayback()
        await owner.progressWritten()
        await owner.checkpointsWritten()
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertTrue(fixture.progressWrites.isEmpty)
        let scope = try WriteScope(identity)
        XCTAssertTrue(try owner.writes.store.pending(OrdinaryViewing.name, in: scope).isEmpty)
        XCTAssertEqual(fixture.tickets, 1)
        try await owner.play(item)
        XCTAssertEqual(owner.playback.request?.startMS, 0)
    }

    func testRefusedAudioLeavesItemPausedAndRetryKeepsTicketStartAndUserMute() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let audio = RefusingPlaybackAudio()
        let (owner, fixture) = try await signedInOwner(origin, audio: audio)
        defer { owner.stop() }
        owner.player.isMuted = true
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, authority: identity.authority, startMS: 2_000))
        let item = try XCTUnwrap(owner.player.currentItem)
        XCTAssertEqual(owner.playback.phase, .paused)
        XCTAssertEqual(owner.playback.sound?.session, .activationFailed)
        XCTAssertEqual(owner.playback.sound?.muted, true)
        XCTAssertEqual(owner.player.rate, 0)
        audio.output = AudioOutput(present: false, volumeZero: true)
        owner.refreshPlaybackSound()
        XCTAssertEqual(owner.playback.sound?.outputPresent, false)
        XCTAssertEqual(owner.playback.sound?.outputVolumeZero, true)
        XCTAssertEqual(owner.playback.sound?.session, .activationFailed)
        XCTAssertTrue(owner.player.isMuted)
        audio.output = AudioOutput(present: true, volumeZero: false)
        XCTAssertEqual(owner.player.currentTime().seconds, 2, accuracy: 0.2)
        audio.refused = false
        owner.resume()
        try await eventually { owner.playback.phase == .playing }
        XCTAssertTrue(owner.player.currentItem === item)
        XCTAssertEqual(owner.playback.sound?.session, .activated)
        XCTAssertTrue(owner.player.isMuted)
        XCTAssertEqual(fixture.tickets, 1)
        owner.stopPlayback()
        await owner.progressWritten()
        XCTAssertGreaterThan(fixture.progressWrites.last?.position_ms ?? 0, 0)
        XCTAssertNil(owner.playback.sound)
    }

    func testPausedGrantReplacementClearsTrackEvidenceAndRejectsOldDisplayReadiness() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie())
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin, audio: RefusingPlaybackAudio())
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, authority: identity.authority, startMS: 2_000))
        let original = try XCTUnwrap(owner.player.currentItem)
        try await eventually { owner.playback.sound?.tracks == .absent }
        let installed = try XCTUnwrap(owner.transport.onItemInstalled)
        var replacement: PlaybackSound?
        owner.transport.onItemInstalled = { [weak owner] in
            installed()
            replacement = owner?.playback.sound
        }
        defer { owner.transport.onItemInstalled = installed }
        try await owner.transport.renew()
        XCTAssertFalse(original === owner.player.currentItem)
        XCTAssertEqual(replacement?.session, .activationFailed)
        XCTAssertEqual(replacement?.tracks, .unknown)
        XCTAssertEqual(replacement?.selection, .unknown)
        XCTAssertNil(replacement?.itemTrackEnabled)
        owner.primaryDisplayReady(original)
        XCTAssertNil(owner.playback.readiness.displayMS)
        try await eventually { owner.playback.sound?.tracks == .absent }
        XCTAssertEqual(owner.playback.phase, .paused)
        XCTAssertEqual(owner.player.rate, 0)
        XCTAssertEqual(fixture.tickets, 2)
    }

    func testAProductRequestPlaysFromItsStartWithoutBrowseAndClosesKeepingTheSession() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        XCTAssertTrue(owner.playback.substrateReady)
        XCTAssertEqual(owner.playback.phase, .idle)
        let request = productRequest(file: origin.mediaID, authority: identity.authority, startMS: 45_000)
        try await owner.play(request)
        XCTAssertTrue(owner.items.isEmpty, "a product request needs no browse")
        XCTAssertEqual(owner.player.currentTime().seconds, 45, accuracy: 0.25)
        try await decoded(owner.player, after: 45)
        try await eventually { owner.playback.phase == .playing }
        XCTAssertEqual(owner.playback.request, request)
        XCTAssertEqual(owner.playback.engine, .primary)
        XCTAssertGreaterThanOrEqual(owner.playback.observation?.positionUS ?? 0, 45_000_000)
        owner.pause()
        XCTAssertEqual(owner.playback.phase, .paused, "Play must be available without another clock callback")
        owner.stopPlayback()
        XCTAssertEqual(owner.playback.phase, .idle)
        XCTAssertNil(owner.playback.request)
        XCTAssertNil(owner.playback.engine)
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNil(owner.playbackStop)
        XCTAssertEqual(owner.session.state.identity, identity, "closing the player ended the session")
        XCTAssertTrue(owner.canBrowse)
        XCTAssertTrue(owner.playback.substrateReady)
        XCTAssertEqual(fixture.tickets, 1)
    }

    func testTheEndOfTheFileEndsPlaybackWithoutAFailure() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, _) = try await signedInOwner(origin)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        try await owner.play(productRequest(file: origin.mediaID, authority: identity.authority, startMS: 13_000))
        try await decoded(owner.player, after: 13)
        try await eventually(seconds: 20) { owner.playback.phase == .ended }
        XCTAssertNil(owner.playbackStop, "the end of the file is not a failure")
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNil(owner.playback.engine)
        XCTAssertEqual(owner.session.state.identity, identity)
        XCTAssertTrue(owner.playback.substrateReady)
    }

    func testARequestFromAnotherSessionIsRefusedBeforeAnyTicket() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 16))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let alice = try XCTUnwrap(owner.session.state.identity?.authority)
        let aliceRequest = productRequest(file: origin.mediaID, authority: alice, startMS: 0)
        try await signIn(owner, as: "bob")
        do {
            try await owner.play(aliceRequest)
            XCTFail("another account's request played")
        } catch PlaybackTransportError.staleAuthority {}
        XCTAssertEqual(fixture.tickets, 0)
        XCTAssertNil(owner.player.currentItem)
        let bob = try XCTUnwrap(owner.session.state.identity?.authority)
        let bobRequest = productRequest(file: origin.mediaID, authority: bob, startMS: 0)
        try await owner.play(bobRequest)
        XCTAssertEqual(fixture.tickets, 1)
        try await owner.logout()
        XCTAssertNil(owner.player.currentItem)
        XCTAssertEqual(owner.playback.phase, .idle)
        XCTAssertNil(owner.playback.request, "the ended session's request survived it")
        XCTAssertFalse(owner.playback.substrateReady)
        do {
            try await owner.play(bobRequest)
            XCTFail("a signed-out session played")
        } catch PlaybackTransportError.staleAuthority {}
        XCTAssertEqual(fixture.tickets, 1)
    }

    func testATicketRefusalIsTypedAndKeepsTheSession() async throws {
        let (owner, fixture) = try await signedInOwner(nil)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let lease = try XCTUnwrap(owner.lifetime)
        // The server knows no such file: its ticket is refused with 404.
        do {
            try await owner.play(productRequest(file: UUID(), authority: identity.authority, startMS: 0))
            XCTFail("a refused ticket played")
        } catch PlaybackTransportError.ticketRefused(let status) {
            XCTAssertEqual(status, 404)
        }
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNotEqual(owner.playback.phase, .loading)
        XCTAssertEqual(owner.session.state.identity, identity)
        XCTAssertTrue(owner.lifetime === lease, "a refused ticket withdrew native permits")
        XCTAssertTrue(owner.canBrowse)
        XCTAssertNotNil(fixture.profile)
    }

    /// Whoever starts a film waits for a server that is away, not for one that is there and fails.
    func testAStartTellsAnErrorOfTheServerFromItsAbsence() async throws {
        let (owner, fixture) = try await signedInOwner(nil)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let id = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        let file = try XCTUnwrap(UUID(uuidString: id))
        let request = productRequest(file: file, authority: identity.authority, startMS: 0)
        fixture.refusals["api/v1/stream/\(id)/ticket"] = 503
        do { try await owner.play(request); XCTFail("it played without a ticket") }
        catch { XCTAssertEqual(error as? PlaybackTransportError, .ticketRefused(status: 503)) }
        fixture.refusals = [:]
        fixture.unanswered["api/v1/stream/\(id)/ticket"] = 100
        do { try await owner.play(request); XCTFail("it played without a ticket") }
        catch { XCTAssertEqual(error as? PlaybackTransportError, .ticketUnavailable) }
        XCTAssertEqual(owner.session.state.identity, identity)
        XCTAssertEqual(fixture.tickets, 0)
    }

    /// A refused ticket would have the server asked again what the account may see.
    func testAnAccountThatMayPlayNoFilmsIsToldSoBeforeAnyTicket() async throws {
        let (owner, fixture) = try await signedInOwner(nil)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let lease = try XCTUnwrap(owner.lifetime)
        fixture.journalAnswer = { path, _, _ in
            guard path.hasSuffix("/playback") else { return nil }
            return NativeResponse(status: 403, headers: ["X-Media-Error": "playback-not-allowed"])
        }
        let file = try XCTUnwrap(UUID(uuidString: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"))
        do {
            try await owner.play(productRequest(file: file, authority: identity.authority, startMS: 0))
            XCTFail("a film played that the server does not allow")
        } catch PlaybackTransportError.notAllowed {}
        XCTAssertEqual(fixture.tickets, 0)
        XCTAssertNil(owner.player.currentItem)
        XCTAssertNotEqual(owner.playback.phase, .loading)
        XCTAssertEqual(owner.session.state.identity, identity)
        XCTAssertTrue(owner.lifetime === lease, "the refusal withdrew native permits")
    }

    func testATokenRotationWhilePlayingLoadsTheItemAgainAtItsPosition() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(durationSeconds: 120))
        defer { origin.stop() }
        let (owner, fixture) = try await signedInOwner(origin)
        defer { owner.stop() }
        let authority = try XCTUnwrap(owner.session.state.identity?.authority)
        try await owner.play(productRequest(file: origin.mediaID, authority: authority, startMS: 40_000))
        try await decoded(owner.player, after: 40)
        try await eventually { owner.playback.phase == .playing }
        let tickets = fixture.tickets
        // A 401 on the current token: the lifecycle rotates the login, which
        // withdraws the bound media credential. The item comes back by itself.
        owner.driver?.send(.unauthorized(epoch: authority.epoch))
        try await eventually(seconds: 20) {
            fixture.tickets == tickets + 1 && owner.player.currentItem != nil && owner.playback.phase == .playing
        }
        XCTAssertEqual(fixture.api.refreshCount, 1)
        XCTAssertNil(owner.playbackStop)
        XCTAssertGreaterThanOrEqual(owner.player.currentTime().seconds, 40, "it started over instead of resuming")
        XCTAssertEqual(owner.session.state.identity?.authority, authority)
        try await decoded(owner.player, after: 40)
    }

    private func signedInOwner(_ origin: AuthenticatedPlaybackFixture?, audio: any NativeAudioSessionPort = SystemAudioSession())
        async throws -> (NativeAuthorityOwner, HintConnection) {
        let fixture = HintConnection()
        if let origin { fixture.playback = (origin, try await origin.start()) }
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, audioSession: audio)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await signIn(owner, as: "alice")
        return (owner, fixture)
    }
    private func productRequest(file: UUID, authority: Authority, startMS: UInt64) -> NativePlaybackRequest {
        NativePlaybackRequest(authority: authority, file: file, logical: UUID(), kind: .movie, title: "Fixture movie",
                              startMS: startMS, facts: EngineFacts(fileExtension: "mp4", videoCodec: "h264", audioCodec: nil,
                                                                   colorTransfer: nil, localEngine: true, primaryRefused: false))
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
    private func eventually(seconds: Double = 5, _ predicate: @MainActor () -> Bool) async throws {
        for _ in 0..<Int(seconds * 50) {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Controlled authority transition did not complete")
        throw NativeRequestError.stale
    }
}

@MainActor
final class RefusingPlaybackAudio: NativeAudioSessionPort {
    var refused = true
    var output = AudioOutput(present: true, volumeZero: false)
    func activatePlayback() throws {
        if refused { throw AudioSessionFailure.activation }
    }
    func deactivate() {}
}
#endif
