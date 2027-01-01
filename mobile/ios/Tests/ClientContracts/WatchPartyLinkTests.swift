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

    func testMoveConfirmsTheSameIntentAndPublishesOneReceiptWithoutEnablingRemoteStarts() async throws {
        func id() -> String { UUID().uuidString.lowercased() }
        let time = Time()
        let boot = id()
        let account = id()
        let identity = NativeSessionIdentity(
            authority: Authority(account: account, server: "local", epoch: 3, corpusRevision: 1),
            access: AccessSnapshot(accountId: account, serverId: "local", policyRevision: 1, corpusRevision: 1,
                                   permittedLibraryIds: [], verifiedAt: "now", expiresAt: "later"),
            deviceID: UUID(), deviceSessionID: UUID())
        let socket = Socket()
        let link = WatchPartyLink(now: { time.us }, identity: { identity }, dial: { _ in socket })
        defer { link.reset(); socket.finish() }
        let target = DeviceKey(accountId: account, clientDeviceId: id())
        let session = id()
        let replacing = id()
        var statuses: [FerrexRemoteCoreFfi.Status] = []
        link.moveStatus = { destination, status in
            XCTAssertEqual(destination, target)
            statuses.append(status)
        }
        link.pump(needed: true)
        try await expect { socket.sent.count == 1 && socket.waiting != nil }
        try socket.deliver(["Welcome": ["boot_id": boot, "server_us": time.us, "party_version": 3,
            "you": ["account_id": account, "client_device_id": identity.deviceID.uuidString]] as [String: Any]])
        try await expect { socket.sent.count == 2 && socket.waiting != nil }
        link.move(session, to: target)
        try await expect { socket.sent.count == 3 }
        guard case .intent(let request, .move(let source, let destination, false)) = socket.sent[2] else {
            return XCTFail("Expected a handoff that requires confirmation")
        }
        XCTAssertEqual(source, session)
        XCTAssertEqual(destination, target)
        try socket.deliver(["IntentStatus": ["id": id(), "status": "Done"]])
        try await expect { socket.waiting != nil }
        XCTAssertEqual(statuses, [.accepted])
        try socket.deliver(["IntentStatus": ["id": request, "status": ["Confirm": ["replacing": replacing]]] as [String: Any]])
        try await expect { statuses.last == .confirm(replacing: replacing) && socket.waiting != nil }
        link.confirmMove()
        try await expect { socket.sent.count == 4 }
        XCTAssertEqual(socket.sent[3], .intent(id: request, intent: .move(session: session, to: target, replace: true)))
        try socket.deliver(["IntentStatus": ["id": request, "status": "Done"]])
        try await expect { socket.sent.count == 5 && statuses.last == .done }
        guard case .state(let state) = socket.sent[4] else { return XCTFail("Missing receipt") }
        XCTAssertFalse(state.acceptsRemoteStart)
        XCTAssertNil(state.session)
        XCTAssertEqual(state.lastIntents.map { $0.intent.id }, [request])
        XCTAssertEqual(state.lastIntents.first?.outcome, .done)
        // A handset controls another playback without taking over its
        // renderer or reusing the Move's confirmation identity.
        try await expect { socket.waiting != nil }
        let other = id()
        link.control(other, action: .pause)
        try await expect { socket.sent.count == 6 }
        guard case .intent(let control, .control(let selected, .pause)) = socket.sent[5] else {
            return XCTFail("Expected a control for the selected session")
        }
        XCTAssertNotEqual(control, request)
        XCTAssertEqual(selected, other)
        try socket.deliver(["IntentStatus": ["id": control, "status": "Done"]])
        try await expect { socket.sent.count == 7 && socket.waiting != nil }
        guard case .state(let receipt) = socket.sent[6] else { return XCTFail("Missing control receipt") }
        XCTAssertEqual(receipt.lastIntents.map { $0.intent.id }, [request, control])
        XCTAssertFalse(receipt.acceptsRemoteStart)
        XCTAssertNil(receipt.session)
        try socket.deliver(["IntentStatus": ["id": control, "status": "Done"]])
        try await expect { socket.waiting != nil }
        XCTAssertEqual(socket.sent.count, 7)
    }

    func testTheLinkSaysThatTheServerRestartsAndWhichRunAnswers() async throws {
        let time = Time()
        let account = UUID().uuidString.lowercased()
        let identity = NativeSessionIdentity(
            authority: Authority(account: account, server: "local", epoch: 3, corpusRevision: 1),
            access: AccessSnapshot(accountId: account, serverId: "local", policyRevision: 1, corpusRevision: 1,
                                   permittedLibraryIds: [], verifiedAt: "now", expiresAt: "later"),
            deviceID: UUID(), deviceSessionID: UUID())
        var sockets: [Socket] = []
        let link = WatchPartyLink(now: { time.us }, identity: { identity }, dial: { _ in
            sockets.append(Socket())
            return sockets[sockets.count - 1]
        })
        defer { link.reset(); sockets.forEach { $0.finish() } }
        var told: [WatchPartyLink.Server] = []
        link.server = { told.append($0) }
        func welcome(_ boot: String) async throws -> Socket {
            // Longer than any wait between two attempts.
            time.us += 6_000_000
            link.pump(needed: true)
            let socket = try XCTUnwrap(sockets.last)
            try await expect { socket.sent.count == 1 && socket.waiting != nil }
            try socket.deliver(["Welcome": ["boot_id": boot, "server_us": time.us, "party_version": 8,
                "you": ["account_id": account, "client_device_id": identity.deviceID.uuidString]] as [String: Any]])
            try await expect { socket.sent.count == 2 && socket.waiting != nil }
            return socket
        }
        let (first, second) = (UUID().uuidString.lowercased(), UUID().uuidString.lowercased())
        _ = try await welcome(first)
        XCTAssertEqual(told, [.answered(boot: first)])
        // A lost connection is nothing that the server does.
        time.us += 9_000_000
        link.pump(needed: true)
        XCTAssertFalse(link.connected)
        let socket = try await welcome(first)
        XCTAssertEqual(told, [.answered(boot: first), .answered(boot: first)])
        try socket.deliver(["Error": ["code": "ServerRestarting"]])
        try await expect { told.last == .restarting && !link.connected }
        _ = try await welcome(second)
        XCTAssertEqual(told.suffix(2), [.restarting, .answered(boot: second)])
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
        var roster: [Device] = []
        link.roster = { _, devices in roster = devices }
        link.pump(needed: true)
        try await expect { first.sent.count == 1 && first.waiting != nil }
        guard case .hello(let hello) = first.sent[0] else { return XCTFail("Hello must go first") }
        XCTAssertFalse(hello.state.acceptsRemoteStart)
        XCTAssertEqual(hello.partyVersion, groupControllerProtocol())
        // The server can negotiate an older version on either connection.
        let welcome: [String: Any] = ["Welcome": ["boot_id": boot, "server_us": time.us, "party_version": 1,
            "you": ["account_id": account, "client_device_id": identity.deviceID.uuidString]] as [String: Any]]
        try first.deliver(welcome)
        try await expect { first.sent.count == 2 && first.waiting != nil }
        try first.deliver(["Pong": ["c0": time.us, "s1": time.us, "s2": time.us]])
        try await expect { link.estimate(time.us) != nil && first.waiting != nil }
        XCTAssertEqual(received, [.welcome(boot: boot, version: 1)])
        // Cross the foreign window boundary and ensure a stale revision
        // cannot change a device selected by the user.
        let devices: [[String: Any]] = (0..<257).map { index in
            ["key": ["account_id": account, "client_device_id": UUID().uuidString],
             "presence": "Online", "caps": ["video": true, "audio": false],
             "state": ["name": "Screen \(index)", "accepts_remote_start": true, "background": false,
                       "volume_ppm": 900_000, "last_intents": []] as [String: Any]]
        }
        try first.deliver(["Roster": ["boot_id": boot, "rev": 3, "devices": devices] as [String: Any]])
        try await expect { roster.count == 257 && first.waiting != nil }
        XCTAssertEqual(roster.last?.state.name, "Screen 256")
        try first.deliver(["Roster": ["boot_id": boot, "rev": 2, "devices": []] as [String: Any]])
        try await expect { first.waiting != nil }
        XCTAssertEqual(roster.count, 257)
        time.us += 9_000_000
        link.pump(needed: true)
        XCTAssertTrue(first.closed)
        XCTAssertTrue(roster.isEmpty)
        XCTAssertNil(link.estimate(time.us))
        XCTAssertEqual(received.last, .disconnected)
        time.us += 500_000
        link.pump(needed: true)
        try await expect { second.sent.count == 1 && second.waiting != nil }
        guard case .hello(let retry) = second.sent[0] else { return XCTFail("Reconnect must start with Hello") }
        XCTAssertEqual(retry.partyVersion, groupControllerProtocol())
        try second.deliver(welcome)
        try await expect { second.sent.count == 2 && second.waiting != nil }
        XCTAssertEqual(received.last, .welcome(boot: boot, version: 1))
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
