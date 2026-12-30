#if canImport(AVFoundation)
import AVFoundation
#endif
import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import XCTest
@testable import FerrexFoundation

final class PlaybackCookieLeaseTests: XCTestCase {
    private let media = UUID(uuidString: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")!
    private let parent = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"

    private func ticket(token: String? = nil, seconds: Int = 299) throws -> PlaybackCookieTicket {
        let value = token ?? "fp1.\(media.uuidString.lowercased()).\(parent).\(String(repeating: "x", count: 43))"
        let data = try JSONSerialization.data(withJSONObject: ["access_token": value, "expires_in": seconds,
                                                                "transport": "cookie_v1", "cookie_name": "ferrex_playback_v1"])
        return try JSONDecoder().decode(PlaybackCookieTicket.self, from: data)
    }

    func testCookieIsPrivateToMediaPathHostAndPort() throws {
        let url = URL(string: "https://media.example.test:8443/prefix/api/v1/stream/\(media.uuidString.lowercased())?transcode_session=\(parent)&asset=index.m3u8")!
        let ticket = try ticket()
        let lease = try PlaybackCookieLease(ticket: ticket, mediaID: media, url: url, requestStartedAt: Date(), elapsed: .seconds(2))
        XCTAssertEqual(lease.cookie.domain, "media.example.test")
        XCTAssertEqual(lease.cookie.path, url.path)
        XCTAssertEqual(lease.cookie.portList?.map(\.intValue), [8443])
        XCTAssertTrue(lease.cookie.isSecure)
        XCTAssertEqual(lease.lifetime, .seconds(297))
        XCTAssertFalse(String(reflecting: ticket).contains(ticket.accessToken))
        XCTAssertFalse(String(reflecting: lease).contains("media.example.test"))
        XCTAssertFalse(HTTPCookieStorage.shared.cookies?.contains(where: { $0.value == ticket.accessToken }) ?? false)
    }

    func testAccountTokensWrongMediaExpiryAndUnscopedURLsAreRejected() throws {
        let path = "/api/v1/stream/\(media.uuidString.lowercased())"
        for target in ["http://media.example.test\(path)", "https://user:password@media.example.test\(path)",
                       "https://media.example.test\(path)?access_token=secret", "https://media.example.test\(path)#fragment",
                       "http://127.0.0.1:8080\(path)", "https://media.example.test/api/v1/stream/\(UUID())"] {
            XCTAssertThrowsError(try PlaybackCookieLease(ticket: ticket(), mediaID: media, url: URL(string: target)!, requestStartedAt: Date(), elapsed: .zero))
        }
        let url = URL(string: "https://media.example.test\(path)")!
        XCTAssertThrowsError(try PlaybackCookieLease(ticket: ticket(token: String(repeating: "x", count: 43)), mediaID: media, url: url, requestStartedAt: Date(), elapsed: .zero))
        XCTAssertThrowsError(try PlaybackCookieLease(ticket: ticket(seconds: 10), mediaID: media, url: url, requestStartedAt: Date(), elapsed: .seconds(10)))
    }

    func testRenewedGrantKeepsTheSessionOnlyCookieForTheSameScope() throws {
        let url = URL(string: "https://media.example.test/api/v1/stream/\(media.uuidString.lowercased())")!
        let first = try PlaybackCookieLease(ticket: ticket(), mediaID: media, url: url, requestStartedAt: Date(), elapsed: .zero)
        // No client-side expiry: the grant window is the lease's, not the cookie's.
        XCTAssertTrue(first.cookie.isSessionOnly)
        XCTAssertNil(first.cookie.expiresDate)
        let renewed = try PlaybackCookieLease(ticket: ticket(seconds: 120), mediaID: media, url: url,
                                              requestStartedAt: Date().addingTimeInterval(250), elapsed: .seconds(1))
        XCTAssertTrue(renewed.renews(first))
        XCTAssertGreaterThan(renewed.expiresAt, first.expiresAt)
        let other = "fp1.\(media.uuidString.lowercased()).\(parent).\(String(repeating: "y", count: 43))"
        XCTAssertFalse(try PlaybackCookieLease(ticket: ticket(token: other), mediaID: media, url: url,
                                               requestStartedAt: Date(), elapsed: .zero).renews(first))
        // A reconnected bridge or another origin needs a new asset even for the same value.
        let moved = URL(string: "https://other.example.test/api/v1/stream/\(media.uuidString.lowercased())")!
        XCTAssertFalse(try PlaybackCookieLease(ticket: ticket(), mediaID: media, url: moved,
                                               requestStartedAt: Date(), elapsed: .zero).renews(first))
    }

    /// The server says what to add to the film's address, and an answer that names another place gets no cookie.
    @MainActor
    func testOnlyTheFilmsOwnAddressIsAskedForMore() async throws {
        let url = URL(string: "https://media.example.test/prefix/api/v1/stream/\(media.uuidString.lowercased())")!
        let lease = try PlaybackCookieLease(ticket: ticket(), mediaID: media, url: url, requestStartedAt: Date(), elapsed: .zero)
        for address in ["https://other.example.test\(url.path)?subtitle=a", "//other.example.test\(url.path)?subtitle=a",
                        "http://media.example.test\(url.path)?subtitle=a", "https://media.example.test:8443\(url.path)?subtitle=a",
                        "/api/v1/users/me", "other?subtitle=a", "../stream?subtitle=a"] {
            do {
                _ = try await lease.fetch(address, limit: 1)
                XCTFail("Asked \(address)")
            } catch LocalMediaError.revoked {}
        }
    }

    func testEpisodeOrderIsScopedToTheTicket() throws {
        let body = """
          {"access_token":"x","expires_in":300,"transport":"cookie_v1","cookie_name":"ferrex_playback_v1",
           "episode_sequence":{"episodes":["b","a"],"stop_after":["b"],
             "markers":[{"kind":"opening","start_ms":2000,"end_ms":92000},{"kind":"post_credits","start_ms":92000,"end_ms":99000}]}}
          """
        let profiled = try JSONDecoder().decode(PlaybackCookieTicket.self, from: Data(body.utf8))
        XCTAssertEqual(profiled.episodeSequence?.episodes, ["b", "a"])
        XCTAssertEqual(profiled.episodeSequence?.stopAfter, ["b"])
        let markers = try XCTUnwrap(profiled.episodeSequence?.markers)
        XCTAssertEqual(markers.count, 2)
        XCTAssertFalse(markers[0].active(seconds: 1.999, duration: 130))
        XCTAssertTrue(markers[0].active(seconds: 2, duration: 130))
        XCTAssertFalse(markers[0].active(seconds: 92, duration: 130))
        XCTAssertFalse(markers[0].active(seconds: 2, duration: 92))
        XCTAssertFalse(markers[1].active(seconds: 94, duration: 130))
        XCTAssertNil(try ticket().episodeSequence)
    }

    func testTheTicketBringsTheAccountsLanguages() throws {
        func defaults(_ extra: String) throws -> PlaybackCookieTicket.Defaults? {
            let json = #"{"access_token":"x","expires_in":300,"transport":"cookie_v1","cookie_name":"ferrex_playback_v1"\#(extra)}"#
            return try JSONDecoder().decode(PlaybackCookieTicket.self, from: Data(json.utf8)).defaults
        }
        XCTAssertNil(try defaults(""), "An older server says nothing of them")
        XCTAssertEqual(try defaults(#","playback_defaults":{"language":"de","region":"AT","subtitle_mode":"on"}"#),
                       .init(language: "de", region: "AT", subtitleMode: "on"))
    }

    func testLoopbackKeepsExactCapabilityPathAndPort() throws {
        let url = URL(string: "http://127.0.0.1:41234/__ferrex_connect/opaque/api/v1/stream/\(media.uuidString.lowercased())")!
        let lease = try PlaybackCookieLease(ticket: ticket(), mediaID: media, url: url, requestStartedAt: Date(), elapsed: .zero)
        XCTAssertEqual(lease.cookie.path, url.path)
        XCTAssertEqual(lease.cookie.portList?.map(\.intValue), [41234])
        XCTAssertFalse(lease.cookie.isSecure)
        XCTAssertTrue(PlaybackCookieLease.containsEnabledProxy(["__SCOPED__": ["en0": ["ProxyAutoConfigEnable": 1]]]))
        XCTAssertFalse(PlaybackCookieLease.containsEnabledProxy(["HTTPEnable": 0]))
    }

    #if canImport(AVFoundation) && canImport(CFNetwork)
    @MainActor
    func testAccountChangeDiscardsAnOutstandingTicket() async throws {
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        let issued = try ticket()
        let media = self.media
        var pending: CheckedContinuation<PlaybackCookieTicket, Never>?
        let task = Task { @MainActor in
            try await transport.replace(url: URL(string: "https://media.example.test/api/v1/stream/\(media.uuidString.lowercased())")!, mediaID: media) {
                await withCheckedContinuation { pending = $0 }
            }
        }
        while pending == nil { await Task.yield() }
        transport.invalidate()
        pending?.resume(returning: issued)
        do { try await task.value; XCTFail("stale authority installed") } catch { }
        XCTAssertNil(player.currentItem)
        XCTAssertFalse(player.allowsExternalPlayback)
    }

    @MainActor
    func testInvalidationCancelsTicketAcquisition() async throws {
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        let issued = try ticket()
        let media = self.media
        var started = false
        var cancelled = false
        let task = Task { @MainActor in
            try await transport.replace(url: URL(string: "https://media.example.test/api/v1/stream/\(media.uuidString.lowercased())")!, mediaID: media) {
                started = true
                do { try await Task.sleep(for: .seconds(60)) }
                catch { cancelled = true; throw error }
                return issued
            }
        }
        while !started { await Task.yield() }
        transport.invalidate()
        _ = await task.result
        XCTAssertTrue(cancelled)
        XCTAssertNil(player.currentItem)
    }

    /// The first bytes do not count, unless there are no others.
    @MainActor
    func testWhatAFastConnectionHandsOverInOneGoIsMeasuredToo() async throws {
        let origin = try AuthenticatedPlaybackFixture(bytes: Data(count: 600_000))
        defer { origin.stop() }
        let url = try await origin.start()
        let ticket = try await PlaybackCookieTicketLoader.load(authorizedRequest: origin.ticketRequest(stream: url), streamURL: url)
        let lease = try PlaybackCookieLease(ticket: ticket, mediaID: origin.mediaID, url: url, requestStartedAt: Date(), elapsed: .zero)
        let found = await lease.measure(500_000, within: .milliseconds(2500))
        XCTAssertGreaterThan(try XCTUnwrap(found).bytes, 0)
    }

    #endif

}
