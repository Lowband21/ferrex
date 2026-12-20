import XCTest
@testable import FerrexFoundation

/// The answer limit a product request hands the host's exchange. Portable, so
/// the Linux host tests run it too.
final class NativeRequestLimitTests: XCTestCase {
    func testPhotoBytesStayBinaryAndCannotBeReplayedOnRefresh() throws {
        let bytes = Data([0xff, 0xd8, 0xff, 0x00])
        var request = NativeRequest(.post, path: "api/v1/artwork/uploads/fixture", body: .artwork(bytes))
        let prepared = try NativePreparedRequest(request)
        XCTAssertEqual(prepared.headers["Content-Type"], "application/octet-stream")
        XCTAssertEqual(prepared.body, bytes)
        XCTAssertFalse(prepared.replayAfterRefresh)
        request.body = .artwork(Data(count: (8 << 20) + 1))
        XCTAssertThrowsError(try NativePreparedRequest(request))
    }

    func testTheLimitIsTheRequestsHeldToTheSeams() throws {
        let cap = NativePreparedRequest.maximumBodyBytes
        func limit(_ requested: Int?) throws -> Int {
            try NativePreparedRequest(NativeRequest(path: "api/v1/images/blob", maximumResponseBytes: requested)).responseLimit
        }
        XCTAssertEqual(try limit(nil), cap, "The seam's limit by default")
        XCTAssertEqual(try limit(8 << 20), 8 << 20)
        XCTAssertEqual(try limit(cap), cap)
        XCTAssertEqual(try limit(cap + 1), cap, "Never above the seam's limit")
        XCTAssertEqual(try limit(.max), cap)
        XCTAssertEqual(try limit(0), 0)
        XCTAssertEqual(try limit(-1), 0, "A negative limit takes no body")
        XCTAssertEqual(try NativePreparedRequest(NativeWebSocketRequest(path: "api/v1/remote")).responseLimit, cap)
        XCTAssertNotEqual(NativeRequest(path: "api/v1/probe", maximumResponseBytes: 1), NativeRequest(path: "api/v1/probe"),
                          "The limit is part of the request's value")
    }
}
