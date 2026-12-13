import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexFoundation

/// Check the instructions used by the real transport at the point where it
/// prepares a request. Both reference resolution and Discover use POST.
final class FeatureTransportTests: XCTestCase {
    private let grant = FeatureGrant(
        accountId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        serverId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        policyRevision: 12, corpusRevision: 43,
        permittedLibraries: ["cccccccc-cccc-4ccc-8ccc-cccccccccccc"]
    )

    func testPOSTReadAndCommandKeepDifferentDeliveryRules() throws {
        let requestID = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
        let movie = ContentId(kind: .movie, mediaId: "dddddddd-dddd-4ddd-8ddd-dddddddddddd")
        let resolve = try ReferenceRequestHandle(grant: grant, requestId: requestID, items: [movie])
        let batch = try resolve.request()
        let prepared = try NativePreparedRequest(batch.native(content: true))
        XCTAssertEqual(prepared.method, "POST")
        XCTAssertEqual(prepared.path, "api/v1/media/references:resolve")
        XCTAssertEqual(prepared.body, batch.body)
        XCTAssertEqual(prepared.responseLimit, min(Int(batch.maximumBytes), NativePreparedRequest.maximumBodyBytes))
        XCTAssertTrue(prepared.replayAfterRefresh)
        XCTAssertEqual(prepared.evidence, [.accessRefusal, .reachability])

        let discovery = try DiscoverRequestHandle(grant: grant, requestId: requestID, text: "Winter series")
        let command = try NativePreparedRequest(discovery.start().native(content: false))
        XCTAssertEqual(command.method, "POST")
        XCTAssertFalse(command.replayAfterRefresh)
        XCTAssertEqual(command.evidence, [.reachability])
    }

    func testRemovingASignInDoesNotAcquireReadRetryOrContentAuthority() throws {
        let account = try AccountClientHandle(grant: grant, deviceSession: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee", full: true)
        let read = try NativePreparedRequest(account.signIns().native(content: false))
        let end = try account.endSignIn(session: "ffffffff-ffff-4fff-8fff-ffffffffffff")
        let removal = try NativePreparedRequest(end.native(content: false))
        XCTAssertEqual(removal.method, "DELETE")
        XCTAssertNil(removal.body)
        XCTAssertEqual(removal.evidence, [.reachability])
        XCTAssertTrue(read.replayAfterRefresh)
        XCTAssertFalse(removal.replayAfterRefresh)
    }
}
