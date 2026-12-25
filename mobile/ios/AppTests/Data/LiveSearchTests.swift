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
    private var operation: String { "api/v1/discovery/requests/" + LibraryFixtures.id(0xabc) }
    private var proposal: String { "api/v1/discovery/proposals/" + LibraryFixtures.id(0x901) }

    @MainActor
    private func discoverable(_ fixture: CorpusDataFixture) throws -> LiveCollectionBuilder {
        fixture.data.makeRequestID = { LibraryFixtures.id(0xabc) }
        let builder = LiveCollectionBuilder(data: fixture.data)
        builder.waitForPoll = { try Task.checkCancellation() }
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
        return builder
    }

    private func readback(sequence: Int, complete: Bool) throws -> NativeResponse {
        let body = try JSONSerialization.jsonObject(with: ClientCoreCorpus.discoverSuggestions.body)
        var record = try XCTUnwrap((body as? [String: Any])?["data"] as? [String: Any])
        let parent = try XCTUnwrap(record["proposal"] as? [String: Any])
        var rule = try XCTUnwrap(parent["request"] as? [String: Any])
        let request = try XCTUnwrap(rule.removeValue(forKey: "request_id") as? String)
        rule.removeValue(forKey: "pinned_media_ids")
        rule["version"] = 1
        rule["original_filters"] = rule["filters"]
        rule["steering"] = []
        if !complete {
            record["status"] = "running"
            record.removeValue(forKey: "proposal")
        }
        let snapshot: [String: Any] = [
            "schema_version": 1, "request_id": request, "run_id": LibraryFixtures.id(0x902),
            "execution": "planned", "state": complete ? "finished" : "running", "queued_at_epoch_ms": 1000,
            "observed_at_epoch_ms": 3000, "elapsed_ms": 2000, "timing_complete": true, "stages": []
        ]
        var answer: [String: Any] = [
            "request_id": request, "rule": rule, "record": record,
            "authority": parent.filter { ["owner_id", "server_id", "policy_revision", "corpus_revision"].contains($0.key) },
            "progress": ["sequence": sequence, "server_observed_at_epoch_ms": 5000, "snapshot": snapshot]
        ]
        if complete {
            // Canonical server revision of this exact corpus proposal and its rule.
            answer["proposal_revision"] = "v1:bc03afd4d6b41d034b49287346dc9c692fb46d4124c39e571449530a77aeeb85"
        }
        let data = try JSONSerialization.data(withJSONObject: ["status": "success", "data": answer])
        return NativeResponse(status: 200, body: data)
    }

    @MainActor
    func testBuilderTracksOnlyItsOperationAndRevalidatesPicksBeforeCreatingAWrite() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let builder = try discoverable(fixture)
        let model = CollectionBuilderModel(service: builder)
        model.idea = "Winter series"
        XCTAssertFalse(model.canBuild)
        await model.prepare()
        XCTAssertTrue(model.canBuild)
        XCTAssertEqual(fixture.json.paths(), [capabilities])
        let route = operation
        let json = fixture.json
        json.answer(route, try readback(sequence: 3, complete: false),
                    NativeResponse(status: 503), try readback(sequence: 2, complete: false),
                    try readback(sequence: 4, complete: true))
        builder.waitForPoll = {
            try Task.checkCancellation()
            await MainActor.run {
                if json.count(route) == 3 { json.held = [route] }
            }
        }
        let task = Task { await model.build() }
        await json.waitForHeldRequest()
        XCTAssertEqual(json.waitingCount, 1)
        XCTAssertEqual(model.progress?.sequence, 3, "A delayed operation cannot take the cursor backwards")
        XCTAssertEqual(model.progress?.total, "Total 4s elapsed")
        XCTAssertEqual(model.progress?.stages.count, 3)
        XCTAssertFalse(model.canReviewSave)
        json.release()
        await task.value
        XCTAssertEqual(model.progress?.total, "Total 2s measured")
        XCTAssertEqual(json.paths(), [capabilities, runs, route, route, route, route])
        XCTAssertEqual(model.picks.map(\.title), ["Winter"])
        XCTAssertTrue(model.canReviewSave)
        let review = try XCTUnwrap(model.page?.reviewID)
        let pick = try BuilderPick(item: ContentId(XCTUnwrap(model.picks.first).route.item), included: true)
        fixture.data.makeRequestID = { LibraryFixtures.id(0xdef) }
        let command = try await builder.prepareSave(review: review, title: "Snow days", picks: [pick])
        XCTAssertEqual(command.kind, "create_from_proposal")
        XCTAssertEqual(command.operation, LibraryFixtures.id(0xdef))
        XCTAssertEqual(json.paths().last, route)
        XCTAssertEqual(json.count(route), 5)
        XCTAssertEqual(json.count(runs), 1)
    }

    @MainActor
    func testDirectoryAndBuilderShareAnUnconfirmedSaveAndRetryOnlyOnRequest() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        _ = try discoverable(fixture)
        fixture.json.answer(operation, try readback(sequence: 1, complete: true))
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let writer = LiveAuthoringTests.Recorder()
        features.collectionWriter = writer
        let model = features.builder
        model.idea = "Winter series"
        await model.prepare()
        await model.build()
        model.reviewSave()
        model.title = "Snow days"
        XCTAssertTrue(model.canSave)
        XCTAssertTrue(writer.accepted.isEmpty)
        let earlier = CollectionWrite(kind: "save_edits", operation: LibraryFixtures.id(0xf00),
                                      collection: LibraryFixtures.id(0xb1), body: Data())
        writer.accepted = [earlier]
        await model.save(using: features, in: session)
        XCTAssertEqual(writer.accepted, [earlier])
        XCTAssertNil(model.submission)
        XCTAssertTrue(model.canSave)
        XCTAssertNotNil(model.message)
        model.editPicks()
        XCTAssertFalse(model.showSave)
        XCTAssertEqual(model.title, "Snow days")

        writer.accepted = []
        model.reviewSave()
        writer.next = .unresolved
        fixture.data.makeRequestID = { LibraryFixtures.id(0xdef) }
        await model.save(using: features, in: session)
        let save = try XCTUnwrap(model.submission)
        XCTAssertEqual(save.command.operation, LibraryFixtures.id(0xdef))
        XCTAssertEqual(save.command.kind, "create_from_proposal")
        XCTAssertTrue(model.pendingSave)
        XCTAssertTrue(save.canResolve)
        XCTAssertFalse(model.canSave)
        model.leave()
        let pending = try await features.outstanding(in: session)
        let restored = try XCTUnwrap(pending.first)
        XCTAssertTrue(restored === save)
        await restored.update(using: features)
        XCTAssertEqual(writer.resolutions, [false])
        XCTAssertEqual(features.collectionRevision, 0)
        writer.next = .committed(available: true)
        await restored.update(using: features, resolve: true)
        XCTAssertEqual(writer.resolutions, [false, true])
        XCTAssertEqual(features.collectionRevision, 1)
        XCTAssertEqual(writer.accepted, [save.command])
        XCTAssertTrue(model.saved)
        XCTAssertFalse(model.pendingSave)
        XCTAssertEqual(fixture.json.paths(), [capabilities, runs, operation, operation])
    }

    @MainActor
    func testRetryAfterAConnectionFailureRechecksSupportWithoutStartingADraft() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let service = try discoverable(fixture)
        let model = CollectionBuilderModel(service: service)
        model.idea = "Winter series"
        fixture.json.errors[capabilities] = .unreachable
        await model.prepare()
        XCTAssertFalse(model.canBuild)
        XCTAssertTrue(model.availabilityMessage.contains("connection"))
        fixture.json.errors[capabilities] = nil
        await model.prepare()
        XCTAssertTrue(model.canBuild)
        XCTAssertNil(service.availabilityMessage)
        XCTAssertEqual(fixture.json.count(runs), 0)
    }

    @MainActor
    func testOlderServerCanPreviewWithoutOfferingAnUnverifiableSave() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let builder = try discoverable(fixture)
        let model = CollectionBuilderModel(service: builder)
        model.idea = "Winter series"
        await model.prepare()
        await model.build()
        XCTAssertEqual(fixture.json.paths(), [capabilities, runs, operation, proposal, proposal, proposal])
        XCTAssertEqual(fixture.json.requests.map(\.replayAfterRefresh), [true, false, true, true, true, true])
        let page = try XCTUnwrap(model.page)
        XCTAssertEqual(page.notices, ["Some titles had no description."])
        XCTAssertEqual(page.picks.count, 1)
        XCTAssertFalse(model.canReviewSave)
        XCTAssertNil(model.progress)
        fixture.data.follow(.ready(CorpusSession.identity(policy: 8)))
        XCTAssertFalse(builder.supportsDiscovery)
        if case .ready = await builder.discover("Winter series") { XCTFail("Stale grant") }
        XCTAssertEqual(fixture.json.count(runs), 1)
    }

    @MainActor
    func testCancellingDiscoveryStopsOnlyItsAcknowledgedRun() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let builder = try discoverable(fixture)
        await builder.prepareDiscovery()
        fixture.json.held = [operation]
        let task = Task { await builder.discover("Winter series") }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        task.cancel()
        fixture.json.release()
        _ = await task.value
        for _ in 0..<1000 where fixture.json.count(proposal + "/cancel") == 0 { await Task.yield() }
        XCTAssertEqual(fixture.json.count(proposal + "/cancel"), 1)
        XCTAssertEqual(fixture.json.count(runs), 1)
    }
}
