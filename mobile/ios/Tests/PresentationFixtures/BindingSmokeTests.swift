import XCTest
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexFoundation

final class BindingSmokeTests: XCTestCase {
    @MainActor
    func testRealSharedLayers() async throws {
        XCTAssertTrue(try EngineeringProbe.run().contains("1 selected"))
        let first = SelectionHandle()
        let second = SelectionHandle()
        _ = first.setContext(context: "one")
        _ = second.setContext(context: "two")
        XCTAssertEqual(first.activate(key: "a", ordered: ["a"], toggle: true, range: false).keys, ["a"])
        XCTAssertTrue(second.clear().keys.isEmpty)
        XCTAssertEqual(first.clear().keys, [])
    }

    func testTypedErrorsCrossTheBoundary() {
        XCTAssertThrowsError(try connectionProfile(input: "not a connection")) { error in
            guard case ConnectError.InvalidProfile = error else {
                return XCTFail("Unexpected binding error type")
            }
        }
    }
}

extension BindingSmokeTests {
    /// The endpoint is deliberately local and unserved; no real account or server is used.
    private func closedTestLink() throws -> String {
        let descriptor: [String: Any] = [
            "version": 1, "server_id": "00000000-0000-4000-8000-000000000001",
            "endpoint_key": String(repeating: "11", count: 32), "addresses": ["127.0.0.1:9"],
        ]
        let encoded = try JSONSerialization.data(withJSONObject: descriptor, options: [.sortedKeys])
            .base64EncodedString().replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
        return "ferrex://connect/v1/" + encoded
    }

    @MainActor
    func testCancellationRevocationShutdownAndLifetime() async throws {
        let link = try closedTestLink()
        weak var released: DirectConnection?
        do {
            let connection = try DirectConnection(input: link)
            let input = DiagnosticInput()
            let probes = PlaybackDiagnostics(sink: { input.accept($0) })
            let observer = PlaybackDirectPaths(probes: probes, reconnecting: false)
            XCTAssertTrue(connection.observePaths(observer: observer))
            XCTAssertFalse(connection.observePaths(observer: observer))
            released = connection
            let pending = Task { try await connection.connect() }
            pending.cancel()
            // Cancellation is not authority revocation. Explicitly close before joining.
            connection.stop()
            _ = await pending.result
            XCTAssertEqual(connection.status(), .closed)
            do {
                try await connection.connect()
                XCTFail("Closed connection reconnected")
            } catch ConnectError.Closed { }
            catch { XCTFail("Closed connection returned the wrong error") }
            await connection.shutdown()
            await connection.shutdown()
            XCTAssertTrue(input.events.isEmpty, "retired bridge delivered a path")
        }
        XCTAssertNil(released, "Swift wrapper must not be retained by a finished Rust future")
        let replacement = try DirectConnection(input: link)
        XCTAssertNotEqual(replacement.status(), .closed)
        replacement.stop()
        await replacement.shutdown()
    }
}
