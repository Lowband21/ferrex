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
        // Explicit renewal exercises supported asset replacement, not mutation
        // of the original asset's cookie options. Position comes from AVPlayer.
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
