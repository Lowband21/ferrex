#if canImport(AVFoundation) && canImport(CFNetwork)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

/// What AVFoundation actually sends with an asset's playback cookie, observed
/// at loopback origins: never to another path, host name or port, and never to
/// another port through a redirect, whether or not AVFoundation follows it (that
/// case logs which). `PlaybackCookieLeaseTests` check the cookie's attributes;
/// these check the player's own requests. The direct bridge's capability path
/// is a loopback HTTP URL like these; physical-device routes are separate.
@MainActor
final class PlaybackCookieScopeAcceptanceTests: XCTestCase {
    func testTheCookieIsNotSentToAnotherPathOrKeptInTheSharedJar() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(count: 4096))
        defer { origin.stop() }
        let stream = try await origin.start()
        let lease = try await self.lease(origin, stream)
        let sibling = stream.deletingLastPathComponent().appendingPathComponent(UUID().uuidString.lowercased())
        await probe(sibling, carrying: lease)
        let evidence = origin.snapshot()
        XCTAssertGreaterThan(evidence.requestsOutsideMediaPath, 0, "the probe never reached the origin")
        XCTAssertEqual(evidence.cookiesOutsideMediaPath, 0)
        XCTAssertEqual(evidence.mediaRequests, 0)
        XCTAssertFalse(HTTPCookieStorage.shared.cookies?.contains { $0.value == lease.cookie.value } ?? false,
                       "the playback cookie reached the shared cookie jar")
    }

    func testTheCookieIsNotSentToAnotherHostName() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(count: 4096))
        defer { origin.stop() }
        let stream = try await origin.start()
        let lease = try await self.lease(origin, stream)
        // The same listener, port and path; only the host name differs.
        var other = try XCTUnwrap(URLComponents(url: stream, resolvingAgainstBaseURL: false))
        other.host = "localhost"
        await probe(try XCTUnwrap(other.url), carrying: lease)
        let evidence = origin.snapshot()
        XCTAssertGreaterThan(evidence.otherHostNameRequests, 0, "the probe never reached the origin")
        XCTAssertEqual(evidence.cookiesToOtherHostName, 0)
        XCTAssertEqual(evidence.mediaRequests, 0)
    }

    func testTheCookieIsNotSentToTheSamePathOnAnotherPort() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(count: 4096))
        defer { origin.stop() }
        let stream = try await origin.start()
        let neighbour = try AuthenticatedPlaybackFixture(bytes: Data(count: 4096), mediaID: origin.mediaID,
                                                         capability: origin.capability)
        defer { neighbour.stop() }
        let elsewhere = try await neighbour.start()
        XCTAssertEqual(elsewhere.path, stream.path)
        XCTAssertNotEqual(elsewhere.port, stream.port)
        let lease = try await self.lease(origin, stream)
        await probe(elsewhere, carrying: lease)
        let evidence = neighbour.snapshot()
        XCTAssertGreaterThan(evidence.requests, 0, "the probe never reached the other port")
        XCTAssertEqual(evidence.foreignCookies, 0)
        XCTAssertEqual(evidence.mediaRequests, 0)
    }

    func testARedirectDoesNotCarryTheCookieToAnotherPort() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(count: 4096))
        defer { origin.stop() }
        let stream = try await origin.start()
        let destination = try AuthenticatedPlaybackFixture(bytes: Data(count: 4096), mediaID: origin.mediaID,
                                                           capability: origin.capability)
        defer { destination.stop() }
        let redirected = try await destination.start()
        origin.redirectMedia(to: redirected)
        // The production asset, with its reference restrictions.
        let asset = try await self.lease(origin, stream).makeAsset()
        defer { asset.cancelLoading() }
        if let playable = try? await asset.load(.isPlayable) {
            XCTAssertFalse(playable, "a redirected resource without its cookie must not be playable")
        }
        XCTAssertGreaterThan(origin.snapshot().mediaRequests, 0, "the origin never answered with the redirect")
        let reached = destination.snapshot()
        XCTAssertEqual(reached.foreignCookies, 0)
        XCTAssertEqual(reached.mediaRequests, 0)
        // Either outcome keeps the cookie at its origin; record which one happened.
        print("PlaybackCookieScope redirect:", reached.requests > 0
              ? "followed; \(reached.requests) request(s) arrived without the cookie" : "not followed")
    }

    private func lease(_ origin: AuthenticatedPlaybackFixture, _ stream: URL) async throws -> PlaybackCookieLease {
        let started = Date()
        let ticket = try await PlaybackCookieTicketLoader.load(authorizedRequest: origin.ticketRequest(stream: stream),
                                                               streamURL: stream)
        return try PlaybackCookieLease(ticket: ticket, mediaID: origin.mediaID, url: stream,
                                       requestStartedAt: started, elapsed: .zero)
    }
    /// Let AVFoundation load `url` with the lease's cookie, as an asset would.
    private func probe(_ url: URL, carrying lease: PlaybackCookieLease) async {
        let asset = AVURLAsset(url: url, options: [AVURLAssetHTTPCookiesKey: [lease.cookie]])
        defer { asset.cancelLoading() }
        _ = try? await asset.load(.isPlayable) // each origin refuses these requests
    }
}
#endif
