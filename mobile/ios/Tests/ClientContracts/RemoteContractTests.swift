import Foundation
import XCTest
import FerrexRemoteCoreFfi
@testable import FerrexFoundation

final class RemoteContractTests: XCTestCase {
    // The harness stages the original corpus as RemoteCorpus. Linux may point
    // directly at it; device tests resolve their own bundle, not a host path.
    private func fixture(_ name: String) throws -> Any {
        let url: URL
        if let root = ProcessInfo.processInfo.environment["FERREX_REMOTE_FIXTURES"] {
            url = URL(fileURLWithPath: root).appendingPathComponent(name)
        } else {
            #if SWIFT_PACKAGE
            let bundle = Bundle.module
            #else
            let bundle = Bundle(for: Self.self)
            #endif
            url = try XCTUnwrap(bundle.url(forResource: name, withExtension: nil, subdirectory: "RemoteCorpus"),
                                "Missing staged remote corpus: \(name)")
        }
        let data = try Data(contentsOf: url)
        return try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
    }
    private func bytes(_ value: Any) throws -> Data {
        try JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed, .sortedKeys])
    }
    private func canonical(_ value: Any) throws -> Data {
        try JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed, .sortedKeys])
    }

    func testExistingKotlinAndRustWireCorpus() throws {
        for name in ["client-v1.json", "receipts-v1.json"] {
            for value in try XCTUnwrap(fixture(name) as? [Any]) {
                let decoded = try decodeRemoteClient(bytes: bytes(value))
                let encoded = try encodeRemoteClient(frame: decoded)
                let roundTrip = try JSONSerialization.jsonObject(with: Data(encoded), options: [.fragmentsAllowed])
                XCTAssertEqual(try canonical(roundTrip), try canonical(value))
            }
        }
        for value in try XCTUnwrap(fixture("unknown-fields.json") as? [Any]) {
            _ = try decodeRemoteClient(bytes: bytes(value))
        }
        for value in try XCTUnwrap(fixture("invalid-variants.json") as? [Any]) {
            XCTAssertThrowsError(try decodeRemoteClient(bytes: bytes(value)))
        }
        let ping = try decodeRemoteClient(bytes: Data(#"{"Ping":{"c0":18446744073709551615}}"#.utf8))
        guard case let .ping(c0, rttUs) = ping else { return XCTFail("Expected Ping") }
        XCTAssertEqual(c0, UInt64.max)
        XCTAssertNil(rttUs)
    }

    func testServerCorpusAndBoundedRosterRevisions() throws {
        let frames = try XCTUnwrap(fixture("server-v1.json") as? [[String: Any]])
        let welcome = try XCTUnwrap(frames.first?["Welcome"] as? [String: Any])
        let you = try XCTUnwrap(welcome["you"] as? [String: Any])
        let device = DeviceKey(accountId: try XCTUnwrap(you["account_id"] as? String),
                               clientDeviceId: try XCTUnwrap(you["client_device_id"] as? String))
        let context = RemoteContext(server: "fixture", account: device.accountId, epoch: 1, connection: 2)
        let welcomeBytes = try bytes(["Welcome": welcome])
        for frame in frames {
            let client = RemoteClientHandle(context: context, device: device)
            _ = try client.receive(context: context, bytes: welcomeBytes)
            XCTAssertNotNil(try client.receive(context: context, bytes: bytes(frame)))
        }
        let client = RemoteClientHandle(context: context, device: device)
        _ = try client.receive(context: context, bytes: welcomeBytes)
        var roster = try XCTUnwrap(frames.first(where: { $0["Roster"] != nil })?["Roster"] as? [String: Any])
        let first = try XCTUnwrap((roster["devices"] as? [Any])?.first)
        roster["devices"] = Array(repeating: first, count: 257)
        roster["rev"] = UInt64.max - 1
        _ = try client.receive(context: context, bytes: bytes(["Roster": roster]))
        let boot = try XCTUnwrap(roster["boot_id"] as? String)
        let page = try XCTUnwrap(client.page(context: context, boot: boot, revision: UInt64.max - 1, offset: 0))
        XCTAssertEqual(page.devices.count, 256)
        XCTAssertEqual(page.total, 257)
        XCTAssertTrue(page.hasMore)
        XCTAssertEqual(client.page(context: context, boot: boot, revision: UInt64.max - 1, offset: 256)?.devices.count, 1)
        let oldContext = RemoteContext(server: context.server, account: context.account, epoch: context.epoch, connection: 1)
        roster["rev"] = UInt64.max
        XCTAssertNil(try client.receive(context: oldContext, bytes: bytes(["Roster": roster])))
        _ = try client.receive(context: context, bytes: bytes(["Roster": roster]))
        XCTAssertNil(client.page(context: context, boot: boot, revision: UInt64.max - 1, offset: 256))
        client.invalidate()
        XCTAssertNil(client.page(context: context, boot: boot, revision: UInt64.max, offset: 0))
    }

    private func number(_ value: [String: Any], _ key: String) throws -> UInt64 {
        try XCTUnwrap(value[key] as? NSNumber, key).uint64Value
    }
    private func lead(_ value: [String: Any]) throws -> Lead {
        Lead(startUs: try number(value, "start_us"), seekUs: try number(value, "seek_us"),
             settleUs: try number(value, "settle_us"), rateGainPpm: try number(value, "rate_gain_ppm"),
             startMeasured: try XCTUnwrap(value["start_measured"] as? Bool),
             seekMeasured: try XCTUnwrap(value["seek_measured"] as? Bool),
             rateMeasured: try XCTUnwrap(value["rate_measured"] as? Bool))
    }
    private func timeline(_ value: [String: Any]) throws -> PlaybackTimeline {
        PlaybackTimeline(clockId: try XCTUnwrap(value["clock_id"] as? String),
                         anchorUs: try number(value, "anchor_us"), positionUs: try number(value, "position_us"),
                         ratePpm: try XCTUnwrap(value["rate_ppm"] as? NSNumber).int32Value)
    }
    private func sample(_ value: [String: Any]) throws -> Sample {
        let rendering: Rendering
        switch value["rendering"] as? String {
        case "Loading": rendering = .loading
        case "Playing": rendering = .playing
        case "Paused": rendering = .paused
        case "Buffering": rendering = .buffering
        default: throw NSError(domain: "FixtureRendering", code: 1)
        }
        return Sample(requestedUs: try number(value, "requested_us"), serverUs: try number(value, "server_us"),
                      positionUs: try number(value, "position_us"), rendering: rendering,
                      ratePpm: try XCTUnwrap(value["rate_ppm"] as? NSNumber).int32Value,
                      uncertaintyUs: try number(value, "uncertainty_us"))
    }
    private func action(_ value: Act) -> Any {
        switch value {
        case .mute: return "Mute"
        case .unmute: return "Unmute"
        case .play: return "Play"
        case .pause: return "Pause"
        case let .seek(positionUs): return ["Seek": positionUs]
        case let .rate(ppm): return ["Rate": ppm]
        case let .pace(ppm): return ["Pace": ppm]
        case let .done(proven): return ["Done": proven]
        }
    }

    func testSharedAcquisitionTracesThroughGeneratedSwiftBindings() throws {
        let root = try XCTUnwrap(fixture("acquisition-v1.json") as? [String: Any])
        let scenarios = try XCTUnwrap(root["scenarios"] as? [String: [String: Any]])
        let context = FollowContext(
            remote: RemoteContext(server: "fixture", account: "00000000-0000-0000-0000-000000000001", epoch: 1, connection: 1),
            session: "00000000-0000-0000-0000-000000000002", ownerRevision: 1,
            item: "00000000-0000-0000-0000-000000000003", command: "00000000-0000-0000-0000-000000000004")
        for (name, scenario) in scenarios {
            let driver = FollowHandle(context: context,
                                      leader: try timeline(XCTUnwrap(scenario["leader"] as? [String: Any])), nowUs: 0,
                                      lead: try lead(XCTUnwrap(scenario["lead"] as? [String: Any])))
            var finalLead: Lead?
            for step in try XCTUnwrap(scenario["steps"] as? [[String: Any]]) {
                let now = try number(step, "now_us")
                if let updated = step["retarget"] as? [String: Any] {
                    XCTAssertTrue(driver.retarget(context: context, leader: try timeline(updated), nowUs: now), name)
                }
                let observation = try (step["sample"] as? [String: Any]).map(sample)
                let output = try XCTUnwrap(driver.step(context: context, nowUs: now, sample: observation))
                XCTAssertEqual(try canonical(output.actions.map(action)), try canonical(XCTUnwrap(step["acts"])), "\(name) at \(now)")
                finalLead = output.lead
            }
            XCTAssertEqual(finalLead, try lead(XCTUnwrap(scenario["final_lead"] as? [String: Any])), name)
        }
    }

    @MainActor
    func testNativeEffectPortStopsWhenOwnershipChangesBetweenActions() async throws {
        let root = try XCTUnwrap(fixture("acquisition-v1.json") as? [String: Any])
        let scenarios = try XCTUnwrap(root["scenarios"] as? [String: [String: Any]])
        let scenario = try XCTUnwrap(scenarios["cellular_best_effort"])
        let first = try XCTUnwrap((scenario["steps"] as? [[String: Any]])?.first)
        let context = FollowContext(
            remote: RemoteContext(server: "fixture", account: "00000000-0000-0000-0000-000000000001", epoch: 1, connection: 1),
            session: "00000000-0000-0000-0000-000000000002", ownerRevision: 1,
            item: "00000000-0000-0000-0000-000000000003", command: "00000000-0000-0000-0000-000000000004")
        let player = RevokingPlayer(context: context)
        let follower = RemoteFollower(context: context,
                                      leader: try timeline(XCTUnwrap(scenario["leader"] as? [String: Any])),
                                      nowServerUs: 0, lead: try lead(XCTUnwrap(scenario["lead"] as? [String: Any])),
                                      player: player)
        let observation = try sample(XCTUnwrap(first["sample"] as? [String: Any]))
        XCTAssertNil(follower.observe(from: context, nowServerUs: 0, sample: observation))
        XCTAssertEqual(player.actions, [.mute])
        player.current = true
        XCTAssertNil(follower.observe(from: context, nowServerUs: 20_000, sample: nil))
        XCTAssertEqual(player.actions, [.mute], "Revoked acquisition cannot resume")
    }
}

@MainActor
private final class RevokingPlayer: RemotePlayerPort {
    let context: FollowContext
    var current = true
    var actions: [Act] = []
    init(context: FollowContext) { self.context = context }
    func isCurrent(_ context: FollowContext) -> Bool { current && self.context == context }
    func execute(_ action: Act, context: FollowContext) {
        actions.append(action)
        current = false
    }
}
