#if canImport(AVFoundation) && canImport(CFNetwork)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

/// A scheduled renewal the server could not be asked for (a Wi-Fi to cellular
/// handover, a route being redialed) is asked for again before the cutoff
/// instead of ending playback. Disposable loopback origin; no real server.
@MainActor
final class PlaybackRenewalRetryTests: XCTestCase {
    func testUnansweredScheduledRenewalIsAskedAgainBeforeTheCutoff() async throws {
        // Ten-second windows: renewal is scheduled five seconds in, its first
        // retry two seconds later, both well before the cutoff.
        let fixture = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(),
                                                       renewsInPlace: true, ticketLifetime: 10)
        defer { fixture.stop() }
        let stream = try await fixture.start()
        let request = fixture.ticketRequest(stream: stream)
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        defer { transport.invalidate() }
        var losses: [PlaybackTransportError] = []
        transport.onAuthorityLoss = { losses.append($0) }
        var asked = 0
        try await transport.replace(url: stream, mediaID: fixture.mediaID) {
            asked += 1
            if asked == 2 { throw PlaybackTicketUnavailable() } // the first scheduled renewal finds no route
            return try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream)
        }
        let item = try XCTUnwrap(player.currentItem)
        let deadline = ContinuousClock.now.advanced(by: .seconds(12))
        while asked < 3, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(100)) }
        XCTAssertEqual(asked, 3, "the unanswered renewal was not asked again")
        try await Task.sleep(for: .milliseconds(500)) // the retry's ticket installs
        XCTAssertEqual(losses, [], "an unanswered renewal ended playback")
        XCTAssertTrue(player.currentItem === item, "a grant renewed in place keeps the item")
        XCTAssertEqual(fixture.snapshot().tickets, 2)
        XCTAssertEqual(fixture.snapshot().leakedAccountHeaders, 0)
    }

    func testRefusedScheduledRenewalStillFailsClosed() async throws {
        let fixture = try AuthenticatedPlaybackFixture(bytes: await AuthenticatedPlaybackFixture.movie(),
                                                       renewsInPlace: true, ticketLifetime: 10)
        defer { fixture.stop() }
        let stream = try await fixture.start()
        let request = fixture.ticketRequest(stream: stream)
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        defer { transport.invalidate() }
        var losses: [PlaybackTransportError] = []
        transport.onAuthorityLoss = { losses.append($0) }
        var asked = 0
        try await transport.replace(url: stream, mediaID: fixture.mediaID) {
            asked += 1
            if asked == 2 { throw PlaybackTransportError.staleAuthority } // the session's lease is gone
            return try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream)
        }
        let deadline = ContinuousClock.now.advanced(by: .seconds(9))
        while losses.isEmpty, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(100)) }
        XCTAssertEqual(losses, [.renewalFailed])
        XCTAssertNil(player.currentItem)
        try await Task.sleep(for: .seconds(3))
        XCTAssertEqual(asked, 2, "a refused renewal was retried")
    }
}
#endif
