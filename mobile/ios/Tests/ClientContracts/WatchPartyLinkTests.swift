import Foundation
import XCTest
import FerrexPresentationCore
import FerrexRemoteCoreFfi
@testable import FerrexFoundation

/// Exercise the production reader, writer and clock with an unresponsive
/// first socket. A queued read may still complete after its socket closes.
@MainActor
final class WatchPartyLinkTests: XCTestCase {
    private final class Time {
        var us: UInt64 = 1_000_000
    }

    @MainActor
    private final class Socket: WatchPartySocket {
        var sent: [ClientFrame] = []
        var closed = false
        var waiting: CheckedContinuation<NativeWebSocketMessage, any Error>?

        func send(_ message: NativeWebSocketMessage) async throws {
            guard case .text(let value) = message else { throw NativeRequestError.unsupportedMessage }
            sent.append(try decodeRemoteClient(bytes: Data(value.utf8)))
        }

        func receive() async throws -> NativeWebSocketMessage {
            try await withCheckedThrowingContinuation { waiting = $0 }
        }

        func deliver(_ frame: [String: Any]) throws {
            let continuation = try XCTUnwrap(waiting)
            let data = try JSONSerialization.data(withJSONObject: frame)
            waiting = nil
            continuation.resume(returning: .binary(data))
        }

        func close() { closed = true }
        func finish() {
            waiting?.resume(throwing: NativeRequestError.closed)
            waiting = nil
        }
    }

    private func expect(_ test: @MainActor () -> Bool) async throws {
        let limit = ContinuousClock.now + .seconds(3)
        while !test() && ContinuousClock.now < limit { await Task.yield() }
        guard test() else { XCTFail("Missing socket event"); throw NativeRequestError.closed }
    }

    func testTimedOutConnectionRetiresItsClockAndRejectsLatePartyFrames() async throws {
        let time = Time()
        let boot = UUID().uuidString.lowercased()
        let account = UUID().uuidString.lowercased()
        let identity = NativeSessionIdentity(
            authority: Authority(account: account, server: "local", epoch: 3, corpusRevision: 1),
            access: AccessSnapshot(accountId: account, serverId: "local", policyRevision: 1, corpusRevision: 1,
                                   permittedLibraryIds: [], verifiedAt: "now", expiresAt: "later"),
            deviceID: UUID(), deviceSessionID: UUID())
        let first = Socket()
        let second = Socket()
        var links = [first, second]
        let link = WatchPartyLink(now: { time.us }, identity: { identity }, dial: { request in
            XCTAssertEqual(request.path, "/api/v1/remote")
            guard !links.isEmpty else { throw NativeRequestError.closed }
            return links.removeFirst()
        })
        defer { link.reset(); first.finish(); second.finish() }
        var received: [PartyInput] = []
        link.receive = { received.append($0) }
        link.pump(needed: true)
        try await expect { first.sent.count == 1 && first.waiting != nil }
        guard case .hello(let hello) = first.sent[0] else { return XCTFail("Hello must go first") }
        XCTAssertFalse(hello.state.acceptsRemoteStart)
        let welcome: [String: Any] = ["Welcome": ["boot_id": boot, "server_us": time.us, "party_version": 1,
            "you": ["account_id": account, "client_device_id": identity.deviceID.uuidString]] as [String: Any]]
        try first.deliver(welcome)
        try await expect { first.sent.count == 2 && first.waiting != nil }
        try first.deliver(["Pong": ["c0": time.us, "s1": time.us, "s2": time.us]])
        try await expect { link.estimate(time.us) != nil && first.waiting != nil }
        XCTAssertEqual(received, [.welcome(boot: boot, version: 1)])
        time.us += 9_000_000
        link.pump(needed: true)
        XCTAssertTrue(first.closed)
        XCTAssertNil(link.estimate(time.us))
        XCTAssertEqual(received.last, .disconnected)
        time.us += 500_000
        link.pump(needed: true)
        try await expect { second.sent.count == 1 && second.waiting != nil }
        try second.deliver(welcome)
        try await expect { second.sent.count == 2 && second.waiting != nil }
        try first.deliver(["Party": ["Left": ["room": UUID().uuidString]]])
        let request = UUID().uuidString.lowercased()
        try second.deliver(["Party": ["Rooms": ["request": request, "rooms": []] as [String: Any]]])
        try await expect { received.count == 4 && second.waiting != nil }
        XCTAssertEqual(received.last, .received(event: .rooms(request: request, rooms: [])))
        XCTAssertNil(link.estimate(time.us), "the second link still needs its own clock sample")
        link.pump(needed: false)
        time.us += 2_500_000
        link.pump(needed: false)
        XCTAssertTrue(second.closed)
        XCTAssertFalse(link.connected)
    }
}
