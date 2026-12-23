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

    /// The current grant's hard cutoff does not wait for a renewal: a ticket
    /// source that never answers (and ignores cancellation) still loses the
    /// item at the grant's end, and its late answer cannot bring it back.
    func testCutoffEndsPlaybackWhileARenewalNeverAnswers() async throws {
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
        var stuck: CheckedContinuation<PlaybackCookieTicket, Never>?
        try await transport.replace(url: stream, mediaID: fixture.mediaID) {
            asked += 1
            if asked == 1 { return try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream) }
            return await withCheckedContinuation { stuck = $0 } // the scheduled renewal never hears back
        }
        XCTAssertNotNil(player.currentItem)
        let deadline = ContinuousClock.now.advanced(by: .seconds(14))
        while stuck == nil || player.currentItem != nil, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertNotNil(stuck, "the scheduled renewal never asked for a ticket")
        XCTAssertNil(player.currentItem, "the cutoff waited for a renewal that never answered")
        XCTAssertEqual(losses, [.expired])
        let late = try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream)
        stuck?.resume(returning: late)
        stuck = nil
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(player.currentItem, "a late renewal brought the item back")
        XCTAssertEqual(player.rate, 0)
        XCTAssertEqual(losses, [.expired])
    }

    /// An item that fails is over, also when the server is slow to answer for the next grant.
    func testAnItemThatFailsDuringARenewalIsReported() async throws {
        let fixture = try AuthenticatedPlaybackFixture(bytes: Data("Nothing opens this file".utf8), renewsInPlace: true)
        defer { fixture.stop() }
        let stream = try await fixture.start()
        let request = fixture.ticketRequest(stream: stream)
        let transport = CookiePlaybackTransport(player: AVPlayer())
        defer { transport.invalidate() }
        var losses: [PlaybackTransportError] = []
        transport.onAuthorityLoss = { losses.append($0) }
        var asked = 0
        try await transport.replace(url: stream, mediaID: fixture.mediaID) {
            asked += 1
            if asked > 1 { try await Task.sleep(for: .seconds(60)) }
            return try await PlaybackCookieTicketLoader.load(authorizedRequest: request, streamURL: stream)
        }
        let renewal = Task { try await transport.renew() }
        defer { renewal.cancel() }
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        while losses.isEmpty, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(losses, [.streamFailed])
        XCTAssertEqual(asked, 2)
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
