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

    func testSearchPreservesGroupEvidenceAndOriginalUTF16Offsets() throws {
        let query = SearchQuery(text: "the cafe no", tab: .series, libraries: [id(0xa2)], pageSize: 1, cursor: nil)
        let search = try SearchRequestHandle(grant: grant, query: query)
        XCTAssertEqual(try search.request().path, "/api/v1/search")
        let body = ClientCoreCorpus.searchSeries.body
        let page = try search.decode(status: 200, retryAfter: nil, body: body)
        XCTAssertEqual(page.totalGroups, 2)
        XCTAssertEqual(page.nextCursor, "7b7d")
        let group = try XCTUnwrap(page.groups.first)
        XCTAssertEqual(group.section, .titles)
        XCTAssertTrue(group.parent.highlights.isEmpty)
        let child = try XCTUnwrap(group.episodes.first)
        XCTAssertEqual(child.route.seriesId, group.parent.route.item.mediaId)
        XCTAssertEqual(child.highlights.map { $0.start..<$0.end }, [5..<10, 11..<13])
        let wrongTab = SearchQuery(text: query.text, tab: .movie, libraries: [], pageSize: 1, cursor: nil)
        let other = try SearchRequestHandle(grant: grant, query: wrongTab)
        XCTAssertThrowsError(try other.decode(status: 200, retryAfter: nil, body: body))
    }

    func testDiscoverIsBoundToTheExplicitRunAndContainsNoHistory() throws {
        let request = try DiscoverRequestHandle(grant: grant, requestId: id(0xabc), text: "Winter series")
        let body = try XCTUnwrap(request.start().body)
        let command = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: Any])
        XCTAssertEqual(command["use_watch_history"] as? Bool, false)
        let started = try JSONSerialization.data(withJSONObject: [
            "status": "success", "data": ["proposal_id": id(0x901), "run_id": id(0x902)]
        ])
        let run = try request.started(status: 200, retryAfter: nil, body: started)
        let answer = ClientCoreCorpus.discoverSuggestions.body
        let result = try run.decode(status: 200, retryAfter: nil, body: answer)
        guard case .ready(let page) = result else { return XCTFail("Expected suggestions") }
        XCTAssertEqual(page.choices.first?.facts, ["Series from 2021"])
        XCTAssertEqual(page.choices.first?.interpretation, "A wintry setting.")
        XCTAssertEqual(try run.cancel().path, "/api/v1/discovery/proposals/\(id(0x901))/cancel")
        let stale = try DiscoverRequestHandle(grant: grant, requestId: id(0xdef), text: "Winter series")
        let other = try stale.started(status: 200, retryAfter: nil, body: started)
        XCTAssertThrowsError(try other.decode(status: 200, retryAfter: nil, body: answer))
    }

    func testCollectionsRequireTheOwnerAndOneCompleteRevision() throws {
        let directory = try CollectionDirectoryHandle(grant: grant)
        let page = try directory.decode(status: 200, retryAfter: nil, body: ClientCoreCorpus.collectionDirectory.body)
        XCTAssertEqual(page.collections.map(\.title), ["Weekend"])
        XCTAssertFalse(page.more)
        XCTAssertThrowsError(try directory.request())
        let header = try XCTUnwrap(page.collections.first)
        let members = try CollectionItemsHandle(collection: header.id, revision: header.revision)
        XCTAssertEqual(try members.request().query.first?.value, "normal")
        let body = ClientCoreCorpus.collectionItems.body
        let result = try members.decode(status: 200, retryAfter: nil, body: body)
        XCTAssertEqual(result.items.map(\.item.kind), [.movie, .series, .season, .episode])
        XCTAssertNil(result.items.last?.title)
        let stale = try CollectionItemsHandle(collection: header.id, revision: 18)
        XCTAssertThrowsError(try stale.decode(status: 200, retryAfter: nil, body: body)) { error in
            guard case ResponseError.Conflict = error else { return XCTFail("Expected a revision refusal") }
        }
    }
}
