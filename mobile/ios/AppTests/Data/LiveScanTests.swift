import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
@testable import FerrexClient

final class LiveScanTests: XCTestCase {
    private let permissions = "api/v1/users/me/permissions"
    private var root: String { "api/v1/libraries/" + CorpusSession.movies }

    private func response(_ body: Any, status: Int = 200) throws -> NativeResponse {
        NativeResponse(status: status, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": body]))
    }

    @MainActor
    private func context(_ fixture: CorpusDataFixture) async throws -> AdministrationContext {
        await fixture.ready()
        let rights = String(decoding: ClientCoreCorpus.accountPermissions.body, as: UTF8.self)
            .replacingOccurrences(of: "libraries:read", with: "libraries:scan")
        fixture.json.answer(permissions, NativeResponse(status: 200, body: Data(rights.utf8)))
        fixture.json.answer(root + "/scans:capabilities", try response([
            "version": 1, "durable_run_status": true, "durable_start_commands": true,
            "library_active_runs": true, "start_command_replay": false,
        ] as [String: Any]))
        fixture.json.answer(root + "/scans:active", corpus: ClientCoreCorpus.adminScans)
        return try await AdministrationContext(features: fixture.data.features)
    }

    @MainActor
    func testCheckingAnUnknownCommandNeverStartsAnotherScan() async throws {
        let fixture = CorpusDataFixture()
        let admin = try await context(fixture)
        let operation = LibraryFixtures.id(42)
        fixture.json.answer(root + "/scan-commands/" + operation, try response(["version": 1, "command": NSNull()] as [String: Any]))
        let state = try await admin.resolveScanStart(library: CorpusSession.movies, operation: operation, prior: nil)
        XCTAssertNil(state)
        XCTAssertTrue(fixture.json.requests.allSatisfy { $0.method == .get })
    }

    @MainActor
    func testOnlyTheObservedRunIsPausedAndReadBack() async throws {
        let fixture = CorpusDataFixture()
        let admin = try await context(fixture)
        let runs = try await admin.activeRuns(library: CorpusSession.movies)
        let run = try XCTUnwrap(runs.first)
        let envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.adminScans.body) as? [String: Any])
        let data = try XCTUnwrap(envelope["data"] as? [String: Any])
        var raw = try XCTUnwrap((data["runs"] as? [[String: Any]])?.first)
        let running = try response(["version": 1, "run": raw] as [String: Any])
        raw["status"] = "paused"
        raw["sequence"] = 11
        let paused = try response(["version": 1, "run": raw] as [String: Any])
        fixture.json.answer(root + "/scans/" + run.id, running, paused)
        fixture.json.answer(root + "/scans:pause", try response([
            "scan_id": run.id, "correlation_id": run.correlation, "status": "paused", "mode": "manual",
        ], status: 202))
        let confirmed = try await admin.control(run, action: .pause)
        XCTAssertEqual(confirmed.phase, .paused)
        do {
            _ = try await admin.control(run, action: .pause)
            XCTFail("Phase changed")
        } catch FeatureRequestError.Stale {}
        XCTAssertEqual(fixture.json.count(root + "/scans:pause"), 1)
        XCTAssertEqual(fixture.json.count(root + "/scans:start"), 0)
    }
}
