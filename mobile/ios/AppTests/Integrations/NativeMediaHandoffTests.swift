import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Real session hooks, shared reference decoding and shell navigation, with
/// only the login state and server responses supplied by the test.
@MainActor
final class NativeMediaHandoffTests: XCTestCase {
    private let path = "api/v1/media/references:resolve"
    private let server = CorpusSession.server
    private let episodeID = LibraryFixtures.id(0x401)
    private var link: String {
        "ferrex://media?version=1&server_id=\(server)&kind=episode&media_id=\(episodeID)"
    }

    private func client(_ fixture: CorpusDataFixture, _ runtime: FakeSessionRuntime,
                        _ preferences: UserDefaultsPreferenceStore,
                        store: ShellMemoryStore = ShellMemoryStore()) throws -> ClientAppModel {
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        // The shared corpus contains a batch. Select its episode for this one-ID request.
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body) as? [String: Any])
        var data = try XCTUnwrap(envelope["data"] as? [String: Any])
        let rows = try XCTUnwrap(data["items"] as? [[String: Any]])
        let episode = try XCTUnwrap(rows.first { ($0["media_id"] as? [String: String])?["Episode"] == episodeID })
        data["items"] = [episode]
        envelope["data"] = data
        fixture.json.answer(path, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: FixedClock(), shellStore: store, restoreReader: nil,
            preferences: preferences, makeData: { _ in fixture.data.makeClientData() }))
        app.start()
        return app
    }

    private func finish(_ app: ClientAppModel) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while app.links.notice == .opening, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(2))
        }
        XCTAssertNotEqual(app.links.notice, .opening)
    }

    func testColdEpisodeLinkUsesOneAuthenticatedReferenceAndItsParent() async throws {
        let (preferences, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let fixture = CorpusDataFixture()
        let runtime = FakeSessionRuntime(state: .signedOut(server: LibraryFixtures.server, reason: .noSession))
        let app = try client(fixture, runtime, preferences)
        app.links.receive(link)
        XCTAssertEqual(app.links.notice, .needsLogin)
        XCTAssertTrue(fixture.json.requests.isEmpty)
        runtime.publish(.authenticating(server: LibraryFixtures.server))
        XCTAssertTrue(fixture.json.requests.isEmpty)
        runtime.publish(.ready(CorpusSession.identity()))
        await app.shell.settle()
        app.links.resume()
        try await finish(app)
        XCTAssertNil(app.links.notice)
        let expected = ItemKey(kind: .episode, media: episodeID, series: LibraryFixtures.id(0x201), library: CorpusSession.shows)
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: expected))
        XCTAssertNil(app.player)
        app.links.resume()
        XCTAssertEqual(fixture.json.paths(), [path])
        XCTAssertEqual(fixture.json.requests.first?.method, .post)
    }

    func testPINMovieLinkWithoutALibraryOpensTheVerifiedUncachedDetailOnly() async throws {
        let (preferences, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let fixture = CorpusDataFixture()
        let login = CorpusSession.identity()
        let viewer = NativeSessionIdentity(authority: login.authority, access: login.access,
                                           deviceID: login.deviceID, deviceSessionID: login.deviceSessionID,
                                           loginGeneration: UUID(), scope: .playback)
        let app = try client(fixture, FakeSessionRuntime(state: .ready(viewer)), preferences)
        await app.shell.settle()
        await fixture.data.librariesReady()
        fixture.json.answer(path, corpus: ClientCoreCorpus.movieReference)
        let id = LibraryFixtures.id(0x110) // Absent from the fixture's local archive.
        app.links.receive("ferrex://media?version=1&server_id=\(server)&kind=movie&media_id=\(id)")
        try await finish(app)
        XCTAssertNil(app.links.notice)
        guard case .detail(let item) = app.shell.view.top.surface else { return XCTFail("Movie did not open") }
        XCTAssertEqual(item, ItemKey(kind: .movie, media: id, series: nil, library: CorpusSession.movies))
        let records = try XCTUnwrap(app.detail?.services.records)
        guard case .loaded(.movie(let movie), _) = await records.record(for: item) else {
            return XCTFail("The linked detail could not be read")
        }
        XCTAssertEqual(movie.id, id)
        XCTAssertEqual(movie.library, item.library)
        XCTAssertEqual(movie.file?.id, LibraryFixtures.id(0xf2))
        XCTAssertNil(app.shell.view.playback)
        XCTAssertFalse(app.account.canManageAccount)
        XCTAssertEqual(fixture.json.paths(), [path, path])
    }

    func testColdLinkWaitsForAuthenticatedCollectionRestoreBeforeResolvingTheEpisode() async throws {
        let (preferences, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let store = ShellMemoryStore()
        let original = CorpusSession.identity()
        let login = NativeSessionIdentity(authority: original.authority, access: original.access,
                                          deviceID: original.deviceID, deviceSessionID: original.deviceSessionID,
                                          loginGeneration: UUID())
        let collection = LibraryFixtures.id(0xb1)
        do {
            let first = try client(CorpusDataFixture(), FakeSessionRuntime(state: .ready(login)), preferences, store: store)
            first.shell.select(.collections)
            XCTAssertTrue(first.shell.open(.collectionMembers(collection: collection)))
            first.saveState()
        }

        let fixture = CorpusDataFixture()
        let directory = "api/v1/collections"
        fixture.json.answer(directory, corpus: ClientCoreCorpus.collectionDirectory)
        fixture.json.held = [directory]
        let runtime = FakeSessionRuntime()
        let app = try client(fixture, runtime, preferences, store: store)
        app.links.receive(link)
        XCTAssertEqual(app.links.notice, .needsLogin)
        XCTAssertTrue(fixture.json.requests.isEmpty)
        runtime.publish(.ready(login))
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        XCTAssertEqual(app.shell.view.restore, .resolving)
        app.links.resume()
        XCTAssertEqual(app.links.notice, .waiting)
        XCTAssertEqual(fixture.json.paths(), [directory])
        fixture.json.release()
        await app.shell.settle()
        XCTAssertEqual(app.shell.view.top.surface, .collectionMembers(collection: collection))
        app.links.resume()
        try await finish(app)
        XCTAssertNil(app.links.notice)
        let expected = ItemKey(kind: .episode, media: episodeID, series: LibraryFixtures.id(0x201), library: CorpusSession.shows)
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: expected))
        XCTAssertNil(app.shell.view.playback)
        XCTAssertEqual(fixture.json.paths(), [directory, path])
    }

    func testMismatchedHintsAndAnAnswerFromBeforeACacheClearNeverOpenDetail() async throws {
        let (preferences, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let fixture = CorpusDataFixture()
        let account = CorpusSession.identity()
        let app = try client(fixture, FakeSessionRuntime(state: .ready(account)), preferences)
        await app.shell.settle()
        await fixture.data.librariesReady()
        app.links.receive(link + "&library_id=" + CorpusSession.movies)
        try await finish(app)
        XCTAssertEqual(app.links.notice, .missing)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        fixture.json.held = [path]
        app.links.receive(link)
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.clearCaches(server: account.server, account: account.account)
        fixture.json.release()
        try await finish(app)
        XCTAssertEqual(app.links.notice, .unavailable)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertEqual(fixture.json.paths(), [path, path])
        app.links.receive(link)
        try await finish(app)
        XCTAssertNil(app.links.notice)
        XCTAssertEqual(fixture.json.paths(), [path, path, path])
        XCTAssertEqual(app.shell.view.depth, 2)
    }

    func testNewOrPendingLinksDoNotNavigateUnderACollectionEditor() async throws {
        let (preferences, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let fixture = CorpusDataFixture()
        let app = try client(fixture, FakeSessionRuntime(state: .ready(CorpusSession.identity())), preferences)
        await app.shell.settle()
        await fixture.data.librariesReady()
        let features = try XCTUnwrap(app.browse?.features)
        let item = ItemKey(kind: .episode, media: episodeID, series: LibraryFixtures.id(0x201), library: CorpusSession.shows)
        let editor = CollectionSaveTarget(session: try XCTUnwrap(features.session), intent: .add(item))
        features.saveTarget = editor
        app.links.receive(link)
        try await finish(app)
        XCTAssertEqual(app.links.notice, .busy)
        XCTAssertTrue(fixture.json.requests.isEmpty)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertEqual(features.saveTarget?.id, editor.id)

        // A save sheet can appear without changing the shell caller.
        features.saveTarget = nil
        fixture.json.held = [path]
        app.links.receive(link)
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        features.saveTarget = editor
        fixture.json.release()
        try await finish(app)
        XCTAssertEqual(features.saveTarget?.id, editor.id)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        features.saveTarget = nil
        app.links.resume()
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertEqual(fixture.json.paths(), [path])
    }

    func testCollectionLinkRequiresADirectoryAnswerFromTheSameCacheBinding() async throws {
        let (preferences, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let fixture = CorpusDataFixture()
        let account = CorpusSession.identity()
        let app = try client(fixture, FakeSessionRuntime(state: .ready(account)), preferences)
        await app.shell.settle()
        await fixture.data.librariesReady()
        let directory = "api/v1/collections"
        let collection = LibraryFixtures.id(0xb1)
        let detail = directory + "/" + collection
        let target = "ferrex://collection?version=1&server_id=\(server)&collection_id=\(collection)"
        fixture.json.answer(detail, NativeResponse(status: 403), NativeResponse(status: 404))
        fixture.json.answer(directory, corpus: ClientCoreCorpus.collectionDirectory)
        app.links.receive(target)
        try await finish(app)
        XCTAssertEqual(app.links.notice, .missing)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertEqual(fixture.json.paths(), [detail])
        fixture.json.held = [directory]
        app.links.receive(target)
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.clearCaches(server: account.server, account: account.account)
        fixture.json.release()
        try await finish(app)
        XCTAssertEqual(app.links.notice, .unavailable)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        await fixture.data.librariesReady()
        app.links.receive(target)
        try await finish(app)
        XCTAssertNil(app.links.notice)
        XCTAssertEqual(app.shell.view.top.surface, .collectionMembers(collection: collection))
        XCTAssertEqual(fixture.json.paths(), [detail, detail, directory, detail, directory])
    }
}
