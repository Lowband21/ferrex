import Foundation
import XCTest
import FerrexFoundation
import FerrexConnectFfi
@testable import FerrexClient

final class LiveSearchTests: XCTestCase {
    private let path = "api/v1/search"

    private func page() throws -> NativeResponse {
        // The shared fixture is a size-one page. The live reader asks for 50.
        var root = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.searchSeries.body) as? [String: Any])
        var data = try XCTUnwrap(root["data"] as? [String: Any])
        data["total_groups"] = 1
        data["next_cursor"] = NSNull()
        root["data"] = data
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
    }

    @MainActor
    func testComposedSearchUsesServerCardsWithoutSeriesArchiveOrDiscoveryRun() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let search = try XCTUnwrap(fixture.data.makeClientData().search)
        fixture.json.answer(path, try page())
        let outcome = await search.search(MediaSearchRequest(text: "  the cafe no ", tab: .series, cursor: nil))
        let result = try XCTUnwrap(outcome.page)
        XCTAssertEqual(result.query, "the cafe no")
        XCTAssertEqual(result.totalGroups, 1)
        XCTAssertEqual(result.rows.count, 2)
        guard case .resolved(let series) = result.rows.first, case .resolved(let episode) = result.rows.last else {
            return XCTFail("Expected the series and its matching episode")
        }
        XCTAssertEqual(episode.group, series.group)
        XCTAssertEqual(episode.route.series, series.media)
        XCTAssertEqual(episode.route.library, BrowseID(CorpusSession.shows))
        XCTAssertEqual(episode.poster?.category, .episode)
        XCTAssertEqual(episode.highlights, [5..<10, 11..<13])
        XCTAssertEqual(fixture.json.paths(), [path])
        XCTAssertNil(fixture.data.repository.state.seriesAccessor)
    }

    @MainActor
    func testNoSearchBeforeVerificationOrAfterSessionWithdrawal() async throws {
        let fixture = CorpusDataFixture()
        let search = try XCTUnwrap(fixture.data.makeClientData().search)
        let request = MediaSearchRequest(text: "the cafe no", tab: .series, cursor: nil)
        let unavailable = await search.search(request)
        XCTAssertNil(unavailable.page)
        await fixture.ready()
        fixture.json.answer(path, NativeResponse(status: 403, body: Data("private reason".utf8)))
        let refusal = await search.search(request)
        XCTAssertFalse(try XCTUnwrap(refusal.failure).message.contains("private"))
        XCTAssertEqual(refusal.failure?.retryable, false)
        fixture.data.follow(.noServer(nil))
        let after = await search.search(request)
        XCTAssertNil(after.page)
        XCTAssertEqual(fixture.json.paths(), [path])
    }
}
