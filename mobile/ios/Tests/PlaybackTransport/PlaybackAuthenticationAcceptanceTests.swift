#if canImport(AVFoundation) && canImport(CFNetwork)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

/// Real decoded native playback against a disposable, authenticated HTTP origin.
/// No external account or optional environment configuration is required. This
/// is adapter acceptance; production login, QUIC and physical-device gates are separate.
@MainActor
final class PlaybackAuthenticationAcceptanceTests: XCTestCase {
    func testAuthenticatedPlaybackSeekAndCredentialReplacement() async throws {
        let fixture = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie())
        defer { fixture.stop() }
        var phase = "setup"
        defer {
            let evidence = fixture.snapshot()
            // Counts and stage only; never print request URLs, headers or grants.
            print("Authenticated playback: phase=\(phase), tickets=\(evidence.tickets), media=\(evidence.mediaRequests), ranges=\(evidence.rangeRequests), grants=\(evidence.distinctGrants), accountHeaderLeaks=\(evidence.leakedAccountHeaders)")
        }
        let stream = try await fixture.start()
        let media = fixture.mediaID
        let authorizedRequest = fixture.ticketRequest(stream: stream)
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.urlCache = nil
        let session = URLSession(configuration: configuration)
        defer { session.invalidateAndCancel() }
        let ticketDenied = try await AuthenticatedPlaybackFixture.status(fixture.ticketRequest(stream: stream, authorized: false), session: session)
        XCTAssertEqual(ticketDenied, 401)
        let mediaDenied = try await AuthenticatedPlaybackFixture.status(URLRequest(url: stream), session: session)
        XCTAssertEqual(mediaDenied, 401)
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        defer { transport.invalidate() }
        phase = "initial-acquisition"
        try await transport.replace(url: stream, mediaID: media) {
            try await PlaybackCookieTicketLoader.load(authorizedRequest: authorizedRequest, streamURL: stream)
        }
        let firstItem = try XCTUnwrap(player.currentItem)
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        firstItem.add(output)
        player.play()
        phase = "initial-decode"
        try await observe(player, output: output, after: 1)
        phase = "seek"
        let sought = await player.seek(to: CMTime(seconds: 8, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
        XCTAssertTrue(sought)
        try await observe(player, output: output, after: 8)
        // Every ticket from this origin is a new grant (as after a lapse or a
        // login rotation), so renewal replaces the asset rather than mutating
        // the original asset's cookie options. Position comes from AVPlayer.
        let before = player.currentTime().seconds
        let oldMediaRequest = try fixture.currentMediaRequest(stream: stream)
        phase = "renewal"
        try await transport.renew()
        XCTAssertFalse(player.currentItem === firstItem)
        XCTAssertGreaterThanOrEqual(player.currentTime().seconds, before - 0.25)
        let nextOutput = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        player.currentItem?.add(nextOutput)
        player.play()
        phase = "renewed-decode"
        try await observe(player, output: nextOutput, after: before)
        let oldGrantDenied = try await AuthenticatedPlaybackFixture.status(oldMediaRequest, session: session)
        XCTAssertEqual(oldGrantDenied, 401)
        let evidence = fixture.snapshot()
        XCTAssertEqual(evidence.tickets, 2)
        XCTAssertEqual(evidence.distinctGrants, 2, "Both assets must make authorized media requests with distinct playback grants")
        XCTAssertGreaterThan(evidence.mediaRequests, 1)
        XCTAssertGreaterThan(evidence.rangeRequests, 0)
        XCTAssertEqual(evidence.leakedAccountHeaders, 0)
        transport.invalidate()
        XCTAssertNil(player.currentItem)
        XCTAssertEqual(player.rate, 0)
        phase = "complete"
    }

    func testRenewalOfALiveGrantKeepsTheItemAndANewGrantReplacesIt() async throws {
        let fixture = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(), renewsInPlace: true)
        defer { fixture.stop() }
        let stream = try await fixture.start()
        let request = fixture.ticketRequest(stream: stream)
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        defer { transport.invalidate() }
        var losses = 0
        transport.onAuthorityLoss = { _ in losses += 1 }
        try await transport.replace(url: stream, mediaID: fixture.mediaID) {
            try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream)
        }
        let item = try XCTUnwrap(player.currentItem)
        try await transport.renew()
        XCTAssertTrue(player.currentItem === item, "A renewed grant must keep the item")
        XCTAssertFalse(transport.replacingItem)
        // A new grant (lapse, revocation or login rotation) needs a new asset.
        fixture.endGrant()
        try await transport.renew()
        let replacement = try XCTUnwrap(player.currentItem)
        XCTAssertFalse(replacement === item, "A new grant must replace the item")
        let evidence = fixture.snapshot()
        XCTAssertEqual(evidence.tickets, 3)
        XCTAssertEqual(evidence.leakedAccountHeaders, 0)
        XCTAssertEqual(losses, 0)
        transport.invalidate()
        XCTAssertNil(player.currentItem)
    }

    /// The server renews the grant in place, so the item keeps the cookie its
    /// asset was created with: it keeps decoding and opens new authorized media
    /// requests after that cookie's first window, with no replacement and no
    /// second grant. The origin refuses media outside the current window.
    func testInPlaceRenewalKeepsTheSameItemLoadingPastTheFirstWindow() async throws {
        let movie = try await AuthenticatedPlaybackFixture.movie()
        // Eight-second windows; media paced to about 24 s per full read, so the
        // same item is still loading when the first window ends.
        let fixture = try AuthenticatedPlaybackFixture(bytes: movie, renewsInPlace: true, ticketLifetime: 8,
                                                       pacedPieceBytes: max(1, movie.count / 240))
        defer { fixture.stop() }
        var phase = "setup"
        defer {
            let evidence = fixture.snapshot()
            // Counts and stage only; never print request URLs, headers or grants.
            print("In-place renewal: phase=\(phase), tickets=\(evidence.tickets), media=\(evidence.mediaRequests), afterFirstWindow=\(evidence.mediaRequestsAfterFirstWindow), grants=\(evidence.distinctGrants)")
        }
        let stream = try await fixture.start()
        let request = fixture.ticketRequest(stream: stream)
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        defer { transport.invalidate() }
        var losses = 0
        transport.onAuthorityLoss = { _ in losses += 1 }
        let started = ContinuousClock.now
        phase = "initial-acquisition"
        try await transport.replace(url: stream, mediaID: fixture.mediaID) {
            try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream)
        }
        let item = try XCTUnwrap(player.currentItem)
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        item.add(output)
        player.play()
        // Do not wait for decoded output here: the player may buffer most of the
        // paced file before it starts, and the point is to seek while it loads.
        phase = "first-window"
        var kept = true
        while ContinuousClock.now < started.advanced(by: .seconds(9)) {
            kept = kept && player.currentItem === item && !transport.replacingItem
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertTrue(kept, "Renewal must never replace the item")
        XCTAssertGreaterThanOrEqual(fixture.snapshot().tickets, 2, "Automatic renewal must run within the window")
        // Seeking ahead of what has loaded makes this item open a new request,
        // after the first window, with the cookie its asset was created with.
        phase = "seek-after-first-window"
        let sought = await player.seek(to: CMTime(seconds: 14, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
        XCTAssertTrue(sought)
        phase = "decode-after-first-window"
        try await observe(player, output: output, after: 14)
        let evidence = fixture.snapshot()
        XCTAssertTrue(player.currentItem === item)
        XCTAssertGreaterThan(evidence.mediaRequestsAfterFirstWindow, 0, "The same item must load media after its first window")
        XCTAssertEqual(evidence.distinctGrants, 1)
        XCTAssertEqual(evidence.leakedAccountHeaders, 0)
        XCTAssertEqual(losses, 0)
        phase = "complete"
    }

    /// A new grant replaces the item and seeks it to where the old one was. A
    /// pause made during that seek is the user's latest intent and must win
    /// over the playing rate the replacement captured from the old item.
    func testPauseDuringAReplacementKeepsThePlayerPaused() async throws {
        let movie = try await AuthenticatedPlaybackFixture.movie()
        // Paced media keeps the replacement's seek in progress long enough to
        // pause during it; every ticket is a new grant, so renewal replaces.
        let fixture = try AuthenticatedPlaybackFixture(bytes: movie, pacedPieceBytes: max(1, movie.count / 80))
        defer { fixture.stop() }
        let stream = try await fixture.start()
        let request = fixture.ticketRequest(stream: stream)
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        defer { transport.invalidate() }
        try await transport.replace(url: stream, mediaID: fixture.mediaID) {
            try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream)
        }
        let first = try XCTUnwrap(player.currentItem)
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        first.add(output)
        player.play()
        try await observe(player, output: output, after: 1)
        XCTAssertGreaterThan(player.rate, 0)
        let renewal = Task { @MainActor in try await transport.renew() }
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while !(transport.replacingItem && player.currentItem !== first), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(2))
        }
        XCTAssertTrue(transport.replacingItem, "the pause must come while the replacement is seeking")
        transport.pause()
        try await renewal.value
        XCTAssertFalse(player.currentItem === first)
        XCTAssertEqual(player.rate, 0, "the old item's rate overrode the pause")
        let paused = player.currentTime().seconds
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(player.rate, 0)
        XCTAssertEqual(player.currentTime().seconds, paused, accuracy: 0.05)
        // A later play is a new intent and plays the replacement.
        let next = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        player.currentItem?.add(next)
        player.play()
        try await observe(player, output: next, after: paused)
        XCTAssertEqual(fixture.snapshot().tickets, 2)
        XCTAssertEqual(fixture.snapshot().leakedAccountHeaders, 0)
    }

    private func observe(_ player: AVPlayer, output: AVPlayerItemVideoOutput, after seconds: Double) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(45))
        while clock.now < deadline {
            guard let item = player.currentItem else { throw PlaybackTransportError.renewalFailed }
            if item.status == .failed {
                print("Authenticated playback item failed, code=\((item.error as NSError?)?.code ?? 0)")
                throw PlaybackTransportError.renewalFailed
            }
            let time = player.currentTime()
            if time.isNumeric && time.seconds > seconds && output.hasNewPixelBuffer(forItemTime: time),
               output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) != nil { return }
            try await Task.sleep(for: .milliseconds(50))
        }
        // Never print AVPlayerItem.error or access logs: they may contain URLs.
        throw PlaybackTransportError.renewalFailed
    }
}

#endif
