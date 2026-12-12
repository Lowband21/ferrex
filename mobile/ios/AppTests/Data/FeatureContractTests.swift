import Foundation
import XCTest
import FerrexConnectFfi

/// Replay the same server answers as Android's FeatureContractTest through real Swift bindings.
final class FeatureContractTests: XCTestCase {
    private func id(_ n: Int) -> String { String(format: "00000000-0000-4000-8000-%012x", n) }

    private var grant: FeatureGrant {
        FeatureGrant(accountId: id(0xacc), serverId: id(0x5e), policyRevision: 7, corpusRevision: 11,
                     permittedLibraries: [id(0xa1), id(0xa2)])
    }

    func testOnlyTheMatchingBatchAndGrantCanResolveReferences() throws {
        let items = [ContentId(kind: .movie, mediaId: id(0x101)), ContentId(kind: .series, mediaId: id(0x202)),
                     ContentId(kind: .season, mediaId: id(0x301)), ContentId(kind: .episode, mediaId: id(0x401))]
        let batch = try ReferenceRequestHandle(grant: grant, requestId: id(0xbeef), items: items)
        let answer = ClientCoreCorpus.mediaReferences.body
        XCTAssertEqual(try batch.request().method, .post)
        let rows = try batch.decode(status: 200, retryAfter: nil, body: answer)
        XCTAssertEqual(rows.map(\.item), items)
        XCTAssertNil(rows.first?.route)
        XCTAssertEqual(rows[2].route?.seriesId, id(0x201))
        XCTAssertEqual(rows[3].route?.seasonId, id(0x301))
        let changed = FeatureGrant(accountId: id(0xacc), serverId: id(0x5e), policyRevision: 7, corpusRevision: 11,
                                   permittedLibraries: [id(0xa1)])
        let revoked = try ReferenceRequestHandle(grant: changed, requestId: id(0xbeef), items: items)
        XCTAssertThrowsError(try revoked.decode(status: 200, retryAfter: nil, body: answer)) { error in
            guard case ResponseError.Forbidden = error else { return XCTFail("Unexpected refusal \(error)") }
        }
        let stale = try ReferenceRequestHandle(grant: grant, requestId: id(0xbaad), items: items)
        XCTAssertThrowsError(try stale.decode(status: 200, retryAfter: nil, body: answer))
    }
}
