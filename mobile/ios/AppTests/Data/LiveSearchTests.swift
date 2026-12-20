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

    private let capabilities = "api/v1/discovery/pipeline-capabilities"
    private let runs = "api/v1/discovery/runs"
    private var proposal: String { "api/v1/discovery/proposals/" + LibraryFixtures.id(0x901) }

    @MainActor
    private func discoverable(_ fixture: CorpusDataFixture) throws -> LiveSearch {
        fixture.data.makeRequestID = { LibraryFixtures.id(0xabc) }
        let search = LiveSearch(data: fixture.data)
        search.waitForPoll = { try Task.checkCancellation() }
        let caps: [String: Any] = ["version": 3, "profiles": ["luna"], "enabled": true, "classifier_available": true,
                                   "max_requested_count": 8, "max_evaluated_candidates": 4096]
        let started = ["proposal_id": LibraryFixtures.id(0x901), "run_id": LibraryFixtures.id(0x902)]
        func answer(_ data: [String: Any]) throws -> NativeResponse {
            NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": data]))
        }
        fixture.json.answer(capabilities, try answer(caps))
        fixture.json.answer(runs, try answer(started))
        fixture.json.answer(proposal, try answer(started.merging(["status": "running"]) { _, v in v }),
                            NativeResponse(status: 503, body: Data()),
                            FakeJSONServer.response(ClientCoreCorpus.discoverSuggestions))
        return search
    }

    @MainActor
    func testOnlyTheExplicitActionCanSubmitAndPollAServerSupportedRun() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let search = try discoverable(fixture)
        let model = MediaSearchModel(service: search)
        model.bind(CorpusSession.identity().authority)
        model.editQuery("Winter series")
        XCTAssertFalse(model.state.canDiscover)
        await model.prepareDiscovery()
        XCTAssertTrue(model.state.canDiscover)
        XCTAssertEqual(fixture.json.paths(), [capabilities])
        await model.discover()
        XCTAssertEqual(fixture.json.paths(), [capabilities, runs, proposal, proposal, proposal])
        XCTAssertEqual(fixture.json.requests.map(\.replayAfterRefresh), [true, false, true, true, true])
        XCTAssertEqual(model.state.discoveryStatus, .complete)
        let page = try XCTUnwrap(model.state.outcome?.page)
        XCTAssertEqual(page.discovery?.notices, ["Some titles had no description."])
        XCTAssertEqual(page.rows.count, 1)
        fixture.data.follow(.ready(CorpusSession.identity(policy: 8)))
        XCTAssertFalse(search.supportsDiscovery)
        let stale = await search.discover("Winter series")
        XCTAssertNil(stale.page)
        XCTAssertEqual(fixture.json.count(runs), 1)
    }

    @MainActor
    func testCancellingDiscoveryStopsOnlyItsAcknowledgedRun() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let search = try discoverable(fixture)
        await search.prepareDiscovery()
        fixture.json.held = [proposal]
        let task = Task { await search.discover("Winter series") }
        for _ in 0..<1000 where fixture.json.waitingCount == 0 { await Task.yield() }
        XCTAssertEqual(fixture.json.waitingCount, 1)
        task.cancel()
        fixture.json.release()
        _ = await task.value
        for _ in 0..<1000 where fixture.json.count(proposal + "/cancel") == 0 { await Task.yield() }
        XCTAssertEqual(fixture.json.count(proposal + "/cancel"), 1)
        XCTAssertEqual(fixture.json.count(runs), 1)
    }
}
