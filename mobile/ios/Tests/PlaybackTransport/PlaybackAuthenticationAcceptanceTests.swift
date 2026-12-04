#if canImport(AVFoundation) && canImport(CFNetwork)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

/// Opt-in native proof against an authenticated running fixture server. On a
/// physical phone the harness must establish its own direct bridge first and
/// provide that phone-local URL. These tests never treat a connection link as
/// account authority. The server counterpart records HLS request authorization.
@MainActor
final class PlaybackAuthenticationAcceptanceTests: XCTestCase {
    func testAuthenticatedPlaybackSeekAndCredentialReplacement() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let rawURL = environment["FERREX_PLAYBACK_TEST_URL"],
              let stream = URL(string: rawURL),
              let rawMedia = environment["FERREX_PLAYBACK_TEST_MEDIA"], let media = UUID(uuidString: rawMedia),
              let login = environment["FERREX_PLAYBACK_TEST_LOGIN_TOKEN"]
        else { throw XCTSkip("Requires authenticated native fixture configuration; this is not device acceptance evidence.") }
        var ticketURL = URLComponents(url: stream, resolvingAgainstBaseURL: false)!
        ticketURL.path += "/ticket"
        ticketURL.queryItems = [URLQueryItem(name: "transport", value: "cookie_v1")]
        var request = URLRequest(url: ticketURL.url!)
        request.httpMethod = "GET"
        request.setValue("Bearer \(login)", forHTTPHeaderField: "Authorization")
        let authorizedRequest = request
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        defer { transport.invalidate() }
        try await transport.replace(url: stream, mediaID: media) {
            try await PlaybackCookieTicketLoader.load(authorizedRequest: authorizedRequest, streamURL: stream)
        }
        let firstItem = try XCTUnwrap(player.currentItem)
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        firstItem.add(output)
        player.play()
        try await observe(player, output: output, after: 1)
        let sought = await player.seek(to: CMTime(seconds: 8, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
        XCTAssertTrue(sought)
        try await observe(player, output: output, after: 8)
        // Explicit renewal exercises supported asset replacement, not mutation
        // of the original asset's cookie options. Position comes from AVPlayer.
        let before = player.currentTime().seconds
        try await transport.renew()
        XCTAssertFalse(player.currentItem === firstItem)
        XCTAssertGreaterThanOrEqual(player.currentTime().seconds, before - 0.25)
        let nextOutput = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        player.currentItem?.add(nextOutput)
        player.play()
        try await observe(player, output: nextOutput, after: before)
        transport.invalidate()
        XCTAssertNil(player.currentItem)
        XCTAssertEqual(player.rate, 0)
    }

    private func observe(_ player: AVPlayer, output: AVPlayerItemVideoOutput, after seconds: Double) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(45))
        while clock.now < deadline {
            if player.currentItem?.status == .failed { throw PlaybackTransportError.renewalFailed }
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
