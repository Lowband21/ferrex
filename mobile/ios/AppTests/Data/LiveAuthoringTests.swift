import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class LiveAuthoringTests: XCTestCase {
    @MainActor
    final class Recorder: CollectionWriter {
        var accepted = [CollectionWrite]()
        var resolutions = [Bool]()
        var next: CollectionSaveResult = .pending
        var acceptFails = false
        var onAccept: (() -> Void)?

        func accept(_ command: CollectionWrite, for identity: NativeSessionIdentity) async throws -> CollectionSaveResult {
            accepted.append(command)
            onAccept?()
            if acceptFails { throw NativeRequestError.stale }
            return next
        }

        func outstanding(for identity: NativeSessionIdentity) async throws -> [CollectionWrite] { accepted }

        func disposition(_ operation: String, resolve: Bool, for identity: NativeSessionIdentity) async throws -> CollectionSaveResult? {
            resolutions.append(resolve)
            return next
        }
    }

    @MainActor
    func testLiveCompositionBindsTheBuilderToTheVerifiedWriteOwner() throws {
        let composition = ClientComposition.live()
        let session = SessionModel(runtime: composition.makeRuntime())
        let data = composition.makeData(session)
        let features = try XCTUnwrap(data.features)
        XCTAssertTrue(features.collectionWriter === session)
        XCTAssertFalse(features.canSaveCollections)
        data.session?.follow(.ready(CorpusSession.identity()))
        XCTAssertTrue(features.canSaveCollections)
        let before = try XCTUnwrap(features.session)
        let (writer, _) = try features.writer(for: before)
        XCTAssertTrue(writer === session)
        let draft = features.builder
        draft.idea = "Small town mysteries"
        data.session?.follow(.connecting(server: LibraryFixtures.server))
        XCTAssertFalse(features.canSaveCollections)
        XCTAssertThrowsError(try features.writer(for: before))
        XCTAssertFalse(features.builder === draft)
        XCTAssertTrue(features.builder.idea.isEmpty)

        let stub = SessionModel(runtime: FakeSessionRuntime())
        let readOnly = composition.makeData(stub)
        readOnly.session?.follow(.ready(CorpusSession.identity()))
        XCTAssertNil(readOnly.features?.collectionWriter)
        XCTAssertFalse(try XCTUnwrap(readOnly.features).canSaveCollections)
    }

    private let caps = "api/v1/collections/authoring-capabilities"
    private let preview = "api/v1/collections/browse-preview"

    private func library(_ session: FeatureSession) throws -> SavedQuerySource {
        let offered = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil,
                                                          body: ClientCoreCorpus.catalogIndexCapabilitiesCurrent.body)
        let query = CatalogIndexQuery(sort: .title, order: .ascending, genres: [], contentRatings: [], yearRange: nil,
                                      ratingRange: nil, resolutionRange: nil, watchStatus: nil, search: nil)
        let read = try CatalogIndexRequest(requestId: LibraryFixtures.id(0xbef1),
                                           scope: .library(libraryId: CorpusSession.movies, kind: .movie),
                                           query: query, capabilities: offered, expected: nil)
        let index = try CatalogIndexHandle.decodeAnswer(request: read, status: 200, retryAfter: nil,
                                                        body: ClientCoreCorpus.catalogIndexLibraryMovies.body)
        return try SavedQuerySource(requestID: read.requestId(), session: session,
                                    capture: XCTUnwrap(collectionCapture(index: index)))
    }

    @MainActor
    func testOnlyTheJournalReceivesAConfirmedCommandAndRetryPreservesBytes() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let writer = Recorder()
        features.collectionWriter = writer
        fixture.json.answer(caps, corpus: ClientCoreCorpus.collectionActions)
        fixture.json.answer(preview, corpus: ClientCoreCorpus.collectionPreview)
        let actions = try await features.authoring(in: session)
        let query = try library(session)
        let base = try await features.preview(query, using: actions, in: session)
        let command = try base.prepare(grant: session.grant, operation: LibraryFixtures.id(0x777),
                                       title: "Weekend", previous: nil)
        let save = CollectionSubmission(command, in: session)
        writer.acceptFails = true
        await save.update(using: features)
        XCTAssertTrue(save.failed)
        XCTAssertNil(save.result)
        writer.acceptFails = false
        await save.update(using: features)
        XCTAssertEqual(save.result, .pending)
        XCTAssertEqual(writer.accepted, [command, command])
        XCTAssertEqual(fixture.json.count("api/v1/collections/browse"), 0)
        writer.next = .unresolved
        await save.update(using: features)
        XCTAssertEqual(save.result, .unresolved)
        XCTAssertEqual(writer.resolutions, [false])
        await save.update(using: features, resolve: true)
        XCTAssertTrue(save.failed)
        XCTAssertEqual(writer.resolutions, [false], "This server has not opted in to terminal resolution")
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.collectionActions.body) as? [String: Any])
        var actionsWire = try XCTUnwrap(envelope["data"] as? [String: Any])
        actionsWire["terminal_operation_resolution_v1"] = true
        envelope["data"] = actionsWire
        fixture.json.answer(caps, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        await save.update(using: features)
        XCTAssertTrue(save.canResolve)
        XCTAssertEqual(writer.resolutions, [false, false])
        writer.next = .committed(available: false)
        await save.update(using: features, resolve: true)
        await save.update(using: features)
        XCTAssertEqual(save.result, .committed(available: false))
        XCTAssertEqual(writer.resolutions, [false, false, true])
        XCTAssertEqual(writer.accepted.count, 2)
    }

    @MainActor
    func testWithdrawnOrReplacedSessionCannotSaveOrReceiveLateConfirmation() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let writer = Recorder()
        features.collectionWriter = writer
        fixture.json.answer(caps, corpus: ClientCoreCorpus.collectionActions)
        fixture.json.answer(preview, corpus: ClientCoreCorpus.collectionPreview)
        let actions = try await features.authoring(in: session)
        let query = try library(session)
        let base = try await features.preview(query, using: actions, in: session)
        let command = try base.prepare(grant: session.grant, operation: LibraryFixtures.id(0x777),
                                       title: "This login", previous: nil)
        let save = CollectionSubmission(command, in: session)
        writer.onAccept = { fixture.data.follow(.ready(CorpusSession.identity(policy: 8))) }
        writer.next = .committed(available: true)
        await save.update(using: features)
        XCTAssertTrue(save.failed)
        XCTAssertNil(save.result)
        await save.update(using: features)
        XCTAssertEqual(writer.accepted.count, 1)
        let now = try XCTUnwrap(features.session)
        do {
            _ = try await features.preview(query, using: actions, in: now)
            XCTFail("Reused an old catalog answer")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(fixture.json.count(preview), 1)
    }

    @MainActor
    func testEditingLoadsACompleteBaseAndKeepsARestrictedMemberWhenRenaming() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let writer = Recorder()
        features.collectionWriter = writer
        let directory = "api/v1/collections"
        fixture.json.answer(directory, corpus: ClientCoreCorpus.collectionDirectory)
        fixture.json.answer(caps, corpus: ClientCoreCorpus.collectionActions)
        fixture.json.answer(directory + "/" + LibraryFixtures.id(0xb1) + "/authoring-members", corpus: ClientCoreCorpus.collectionEdit)
        let rows = try await features.directory(in: session)
        let target = try CollectionSaveTarget(session: session, intent: .edit(XCTUnwrap(rows.first)))
        let editor = CollectionEditor(target, features: features)
        await editor.load()
        XCTAssertTrue(editor.ready)
        XCTAssertNil(editor.rows.last?.item)
        editor.toggle("key-1")
        editor.name = "Saturday night"
        await editor.save()
        await editor.save()
        XCTAssertEqual(writer.accepted.count, 1)
        let command = try XCTUnwrap(writer.accepted.first)
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: command.body) as? [String: Any])
        let order = try XCTUnwrap(body["order"] as? [[String: String]])
        XCTAssertEqual(order, [["kind": "existing", "item_key": "opaque"]])
        XCTAssertEqual(body["title"] as? String, "Saturday night")
        XCTAssertEqual(editor.submission?.result, .pending)
        let restored = try await features.outstanding(in: session)
        let pending = try XCTUnwrap(restored.first)
        XCTAssertEqual(pending.command, command)
        writer.next = .conflict
        await pending.update(using: features)
        XCTAssertEqual(pending.result, .conflict)
        XCTAssertEqual(writer.accepted.count, 1, "Checking a restored operation must not submit it again")
    }

    @MainActor
    func testAnAbsentJournalDoesNotAttemptAWriteOrFetchACompletePrivateBase() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let query = try library(session)
        let editor = CollectionEditor(CollectionSaveTarget(session: session, intent: .query(query)), features: features)
        await editor.load()
        await editor.save()
        XCTAssertFalse(editor.ready)
        XCTAssertNil(editor.submission)
        XCTAssertEqual(fixture.json.count(caps), 0)
    }
}
