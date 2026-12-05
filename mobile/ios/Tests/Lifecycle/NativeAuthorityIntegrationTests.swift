#if os(iOS)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class NativeAuthorityIntegrationTests: XCTestCase {
    /// An interruption pauses and never revokes (the reversed policy); a lapse
    /// of the media lease still fences in the original order: the pending
    /// acquisition is cancelled before the player clears and the route retires.
    func testInterruptionPausesWithoutRevokingAndALapseStillFencesInOrder() async throws {
        let player = AVPlayer()
        let transport = CookiePlaybackTransport(player: player)
        var commands: [NativeMediaSession.Command] = []
        let media = NativeMediaSession(player: player, command: { commands.append($0) }, observation: { _ in })
        let host = DirectConnectionHost()
        var order: [String] = []
        let boundary = NativeAuthorityBoundary(invalidateTransport: {
            order.append("transport")
            transport.invalidate()
        }, clearMedia: { media.revoke() }, retireRoute: {
            order.append("route")
            host.invalidate()
        })
        media.beforeRevoke = { boundary.revoke() }
        try media.start()
        defer { media.stop() }
        _ = try await host.connect(input: "https://example.invalid")
        let lifetime = boundary.bind(until: .max, now: { HostClock.sample().continuousUS })
        media.authorize(title: "Fixture", validUntilContinuousUS: HostClock.sample().continuousUS + 60_000_000)
        let endpoint = try host.mediaEndpoint(mediaID: UUID(), lifetime: lifetime)
        let gate = NativeTicketGate(media: endpoint.mediaID)
        defer { gate.finish() }
        let pending = Task { @MainActor in
            try await transport.replace(endpoint: endpoint) { try await gate.acquire() }
        }
        try await gate.started()
        order.removeAll()
        NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil,
            userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue])
        XCTAssertEqual(order, [], "an interruption revoked")
        XCTAssertEqual(commands, [.pause])
        XCTAssertTrue(lifetime.isCurrent)
        XCTAssertNoThrow(try endpoint.resolve())
        media.revoke() // the media lease lapsed
        XCTAssertEqual(order, ["transport", "route"])
        XCTAssertNil(player.currentItem)
        XCTAssertThrowsError(try endpoint.resolve())
        gate.finish() // deliberately ignores cancellation like a late native callback
        do { try await pending.value; XCTFail("revoked acquisition installed media") } catch {}
        XCTAssertNil(player.currentItem)
        XCTAssertFalse(lifetime.isCurrent)
    }

    func testPlainHTTPRouteCannotReceiveAccountCredentials() async throws {
        let host = DirectConnectionHost()
        do { _ = try await host.connect(input: "http://example.invalid"); XCTFail("plaintext account route admitted") } catch {}
        XCTAssertNil(host.profile)
    }

    func testRouteReplacementRejectsCapturedMediaEndpoint() async throws {
        let host = DirectConnectionHost()
        let lifetime = NativeResourceLifetime(until: .max, now: { 0 })
        _ = try await host.connect(input: "https://one.example")
        let captured = try host.mediaEndpoint(mediaID: UUID(), lifetime: lifetime)
        XCTAssertEqual(try captured.resolve().host, "one.example")
        _ = try await host.connect(input: "https://two.example")
        XCTAssertThrowsError(try captured.resolve())
        let current = try host.mediaEndpoint(mediaID: UUID(), lifetime: lifetime)
        XCTAssertEqual(try current.resolve().host, "two.example")
        XCTAssertEqual(String(describing: current), "NativeMediaEndpoint([REDACTED])")
        host.invalidate()
        XCTAssertThrowsError(try current.resolve())
    }

    func testSynchronousRevokeClosesCacheBeforeActorCleanupAndPartitionsAccounts() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let cache = ScopedContentCache(directory: root, now: { 10 })
        let old = NativeResourceLifetime(until: 100, now: { 10 })
        let permit = await cache.activate(scope: .init(server: "server-A", account: "account-A", contentAccess: "policy-1"),
                                          validUntilContinuousUS: 100, lifetime: old)
        try await cache.write(Data("old-account-progress".utf8), name: "movie", permit: permit)
        old.revoke() // no await cache.revoke(): exercises the actor-hop window
        do { _ = try await cache.read("movie", permit: permit); XCTFail("revoked cache remained visible") } catch {}
        let other = NativeResourceLifetime(until: 100, now: { 10 })
        let otherPermit = await cache.activate(scope: .init(server: "server-A", account: "account-B", contentAccess: "policy-1"),
                                               validUntilContinuousUS: 100, lifetime: other)
        let bytes = try await cache.read("movie", permit: otherPermit)
        XCTAssertNil(bytes)
        let serverPermit = await cache.activate(scope: .init(server: "server-B", account: "account-A", contentAccess: "policy-1"),
                                                validUntilContinuousUS: 100, lifetime: other)
        let otherServerBytes = try await cache.read("movie", permit: serverPermit)
        XCTAssertNil(otherServerBytes)
    }
}

@MainActor
private final class NativeTicketGate {
    let media: UUID
    private var pending: CheckedContinuation<PlaybackCookieTicket, Error>?
    private var ready: CheckedContinuation<Void, Never>?
    init(media: UUID) { self.media = media }
    func acquire() async throws -> PlaybackCookieTicket {
        try await withCheckedThrowingContinuation {
            pending = $0
            ready?.resume(); ready = nil
        }
    }
    func started() async throws {
        for _ in 0..<250 {
            if pending != nil { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw PlaybackTransportError.renewalFailed
    }
    func finish() {
        let json: [String: Any] = ["access_token": "fp1.\(media.uuidString.lowercased()).\(UUID().uuidString.lowercased()).\(String(repeating: "a", count: 43))",
            "expires_in": 300, "transport": "cookie_v1", "cookie_name": "ferrex_playback_v1"]
        do {
            let ticket = try JSONDecoder().decode(PlaybackCookieTicket.self, from: JSONSerialization.data(withJSONObject: json))
            pending?.resume(returning: ticket)
        } catch { pending?.resume(throwing: error) }
        pending = nil
    }
}
#endif
