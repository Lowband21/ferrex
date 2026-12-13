import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Relaunch a real navigation handle over stored Rust bytes and answer its
/// effects with the same server-rendered fixtures used by the phone clients.
final class LiveRestoreTests: XCTestCase {
    private let path = "api/v1/media/references:resolve"
    private let collections = "api/v1/collections"

    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    private func login(account: String = CorpusSession.account, server: String = LibraryFixtures.server,
                       serverID: String = CorpusSession.server, policy: Int64 = 7,
                       permitted: [String] = [CorpusSession.movies, CorpusSession.shows],
                       generation: UUID = UUID(), device: UUID? = nil, registration: UUID? = nil) -> NativeSessionIdentity {
        let original = CorpusSession.identity(serverID: serverID, policy: policy, permitted: permitted)
        let access = AccessSnapshot(accountId: account, serverId: serverID, policyRevision: policy, corpusRevision: 11,
                                    permittedLibraryIds: permitted, verifiedAt: original.access.verifiedAt,
                                    expiresAt: original.access.expiresAt)
        return NativeSessionIdentity(authority: Authority(account: account, server: server, epoch: 1, corpusRevision: 11),
                                     access: access, deviceID: device ?? original.deviceID,
                                     deviceSessionID: registration ?? original.deviceSessionID, loginGeneration: generation)
    }

    private func answer(_ indexes: [Int]) throws -> NativeResponse {
        var root = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body) as? [String: Any])
        var data = try XCTUnwrap(root["data"] as? [String: Any])
        let rows = try XCTUnwrap(data["items"] as? [[String: Any]])
        data["items"] = indexes.map { rows[$0] }
        root["data"] = data
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
    }

    private var movie: ItemKey { ItemKey(kind: .movie, media: id(0x101), series: nil, library: CorpusSession.movies) }
    private var episode: ItemKey { ItemKey(kind: .episode, media: id(0x401), series: id(0x201), library: CorpusSession.shows) }

    @MainActor
    private func shell(_ store: ShellMemoryStore, _ fixture: CorpusDataFixture) -> PhoneShellModel {
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        return PhoneShellModel(clock: FixedClock(), store: store, restoreReader: fixture.data.features)
    }

    @MainActor
    func testLiveCompositionUsesTheSessionToReopenDiskStateAndCheckParsedTargets() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let suite = "ferrex.live-restore.\(UUID().uuidString)"
        defer {
            try? FileManager.default.removeItem(at: directory)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        let identity = login()
        let generation = try XCTUnwrap(identity.loginGeneration)
        @MainActor func launch(_ runtime: FakeSessionRuntime) -> ClientAppModel {
            let store = FileShellStateStore(directory: directory)
            let app = ClientAppModel(composition: ClientComposition(
                kind: .live, makeRuntime: { runtime }, clock: FixedClock(), shellStore: store,
                restoreReader: nil, preferences: UserDefaultsPreferenceStore(suiteName: suite),
                makeData: { session in
                    let library = CorpusDataFixture().library
                    let live = LiveClientData(transport: library.transport(), send: { try await session.send($0) })
                    live.makeRequestID = { LibraryFixtures.id(0xbeef) }
                    return live.makeClientData()
                }))
            app.start()
            return app
        }
        do {
            let first = launch(FakeSessionRuntime(state: .ready(identity)))
            first.shell.select(.libraries)
            try XCTUnwrap(first.browse?.search).editQuery("Winter")
            XCTAssertTrue(first.shell.open(.detail(item: episode)))
            first.saveState()
        }

        // Only the real session callbacks bind the data, browse store and
        // shell. Do not inject a restore reader or call follow by hand.
        let runtime = FakeSessionRuntime()
        let app = launch(runtime)
        let search = try XCTUnwrap(app.browse?.search)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertNil(app.shell.envelope)
        XCTAssertEqual(search.state.query, "")
        XCTAssertFalse(runtime.calls.contains(.send(path)))
        runtime.response = try answer([3])
        runtime.publish(.ready(identity))
        await app.shell.settle()
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: episode))
        XCTAssertEqual(search.state.query, "Winter")
        XCTAssertEqual(runtime.calls.filter { $0 == .send(path) }.count, 1)
        let bare = ItemKey(kind: .episode, media: episode.media, series: nil, library: nil)
        let parsed = try await app.resolveContent(.media(bare), for: identity)
        XCTAssertEqual(parsed, .detail(item: episode))
        XCTAssertEqual(app.shell.view.depth, 2)
        XCTAssertNil(app.shell.view.playback)
        runtime.publish(.failed(.unavailable(server: identity.authority.server, cause: .unreachable,
                                              cachedContent: false, retryAtUS: nil)))
        XCTAssertNil(app.shell.envelope)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertEqual(search.state.query, "")
        let reduced = login(policy: 8, permitted: [CorpusSession.movies], generation: generation)
        runtime.publish(.ready(reduced))
        await app.shell.settle()
        XCTAssertEqual(app.shell.view.top.surface, .root)
        let denied = try await app.resolveContent(.media(episode), for: reduced)
        XCTAssertNil(denied)
        runtime.publish(.ready(login(account: id(0xace))))
        await app.shell.settle()
        XCTAssertEqual(search.state.query, "")
        do {
            _ = try await app.resolveContent(.media(bare), for: identity)
            XCTFail("An old parsed target was admitted under a different login")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(runtime.calls.filter { $0 == .send(path) }.count, 2)
        XCTAssertNil(app.shell.view.playback)
    }

    @MainActor
    func testRelaunchWaitsForSignInResolvesOnlyGrantedTargetsAndNeverReplaysPlayback() async throws {
        let fixture = CorpusDataFixture()
        let store = ShellMemoryStore()
        let identity = login()
        await fixture.ready(identity)
        let phase = ShellSessionPhase(.ready(identity))
        let first = shell(store, fixture)
        first.follow(phase)
        first.select(.libraries)
        XCTAssertTrue(first.open(.detail(item: movie)))
        XCTAssertTrue(first.open(.detail(item: episode)))
        XCTAssertTrue(first.changeEnvelope {
            $0.movieLibraryId = CorpusSession.movies
            $0.seriesLibraryId = CorpusSession.shows
            $0.searchQuery = "winter"
            $0.viewports = [
                ShellViewport(key: "library:Movies:\(CorpusSession.movies):Wide:query:all",
                              itemId: "old-id", index: 4, offset: 5),
                ShellViewport(key: "library:Series:\(CorpusSession.shows):Wide:query:all",
                              itemId: "episode", index: 6, offset: 2),
            ]
        })
        first.saveState()
        let narrowed = login(permitted: [CorpusSession.shows], generation: try XCTUnwrap(identity.loginGeneration))
        let shell = shell(store, fixture)
        shell.follow(.pending)
        XCTAssertEqual(shell.view.destination, .home)
        XCTAssertNil(shell.envelope)
        XCTAssertTrue(fixture.json.requests.isEmpty)
        await fixture.ready(narrowed)
        fixture.json.answer(path, try answer([3]))
        let player = ShellFakePlayback()
        shell.playback = player
        shell.follow(ShellSessionPhase(.ready(narrowed)))
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.depth, 2)
        XCTAssertEqual(shell.view.top.surface, .detail(item: episode))
        XCTAssertNil(shell.envelope?.movieLibraryId)
        XCTAssertEqual(shell.envelope?.seriesLibraryId, CorpusSession.shows)
        XCTAssertEqual(shell.envelope?.searchQuery, "winter")
        XCTAssertEqual(shell.envelope?.viewports.map(\.index), [6])
        XCTAssertNil(shell.envelope?.viewports.first?.itemId)
        XCTAssertNil(shell.view.playback)
        XCTAssertEqual(player.presented, 0)
        XCTAssertEqual(fixture.json.paths(), [path], "No lookup of the revoked movie, journal, or playback endpoint")
    }

    @MainActor
    func testMissingAndMovedItemsAndHiddenCollectionsArePrunedWhileAReadFailureOffersRetry() async throws {
        let fixture = CorpusDataFixture()
        let identity = login()
        await fixture.ready(identity)
        let phase = ShellSessionPhase(.ready(identity))
        let store = ShellMemoryStore()
        let first = shell(store, fixture)
        first.follow(phase)
        first.select(.collections)
        XCTAssertTrue(first.open(.collectionMembers(collection: id(0xb1))))
        XCTAssertTrue(first.open(.collectionMembers(collection: id(0xb2))))
        XCTAssertTrue(first.open(.detail(item: movie)))
        let moved = ItemKey(kind: .episode, media: id(0x401), series: id(0x202), library: CorpusSession.shows)
        XCTAssertTrue(first.open(.detail(item: moved)))
        let shell = shell(store, fixture)
        fixture.json.answer(path, try answer([0, 3]))
        shell.follow(phase)
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .failed, "A missing endpoint is not a deletion")
        XCTAssertEqual(shell.view.destination, .home)
        fixture.json.answer(collections, corpus: ClientCoreCorpus.collectionDirectory)
        shell.retryRestore()
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.depth, 2)
        XCTAssertEqual(shell.view.top.surface, .collectionMembers(collection: id(0xb1)))
        XCTAssertEqual(fixture.json.count(collections), 2)
        XCTAssertEqual(fixture.json.count(path), 2)
    }

    @MainActor
    func testAnUnavailableLibraryListDoesNotEraseTheStoredSelectionOnRelaunch() async throws {
        let identity = login()
        let stored = ShellMemoryStore()
        let first = CorpusDataFixture()
        await first.ready(identity)
        let prior = shell(stored, first)
        prior.follow(ShellSessionPhase(.ready(identity)))
        XCTAssertTrue(prior.open(.detail(item: episode)))
        XCTAssertTrue(prior.changeEnvelope { $0.seriesLibraryId = CorpusSession.shows })
        prior.saveState()

        // A cold launch has no usable library cache.
        let next = CorpusDataFixture()
        next.library.statuses["api/v1/libraries"] = 503
        await next.ready(identity)
        next.json.answer(path, try answer([3]))
        let current = shell(stored, next)
        current.follow(ShellSessionPhase(.ready(identity)))
        await current.settle()
        XCTAssertEqual(current.view.restore, .failed)
        XCTAssertEqual(current.view.destination, .home)

        next.library.statuses.removeValue(forKey: "api/v1/libraries")
        current.retryRestore()
        await current.settle()
        XCTAssertEqual(current.view.restore, .idle)
        XCTAssertEqual(current.envelope?.seriesLibraryId, CorpusSession.shows)
        XCTAssertEqual(current.view.top.surface, .detail(item: episode))
    }

    @MainActor
    func testWarmCatalogDoesNotProveSavedLibraryStillExistsAndRetryPreservesTheCatalog() async throws {
        let fixture = CorpusDataFixture()
        let identity = login()
        await fixture.ready(identity)
        let data = fixture.data
        let session = try XCTUnwrap(data.featureSession)
        let selected = data.repository.state.selectedLibraryId
        XCTAssertNotNil(data.repository.state.movieAccessor)
        XCTAssertTrue(data.repository.state.libraries.contains { $0.id == CorpusSession.shows })
        fixture.library.statuses["api/v1/libraries"] = 503
        do {
            _ = try await data.restoreLibraries(in: session)
            XCTFail("A cached listing cannot confirm or discard a saved selection")
        } catch NativeRequestError.notReady {}
        fixture.library.statuses.removeValue(forKey: "api/v1/libraries")
        fixture.library.libraries.removeAll { $0.id == CorpusSession.shows }
        let result = try await data.restoreLibraries(in: session)
        XCTAssertNil(result[CorpusSession.shows])
        XCTAssertEqual(result[CorpusSession.movies], .movies)
        XCTAssertEqual(data.repository.state.selectedLibraryId, selected)
        XCTAssertNotNil(data.repository.state.movieAccessor)
        fixture.library.libraries = Array(repeating: try XCTUnwrap(fixture.library.libraries.first), count: 2)
        do {
            _ = try await data.restoreLibraries(in: session)
            XCTFail("An ambiguous listing cannot confirm a selection")
        } catch LibraryWireError.mismatch {}
    }

    @MainActor
    func testDelayedDirectoryCannotConfirmASelectionAfterNewSignInWithTheSameGrant() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready(login())
        let data = fixture.data
        let session = try XCTUnwrap(data.featureSession)
        fixture.library.held.insert("api/v1/libraries")
        let read = Task { try await data.restoreLibraries(in: session) }
        await LibraryFixtures.settle { fixture.library.waitingCount == 1 }
        XCTAssertEqual(fixture.library.waitingCount, 1)
        data.follow(.ready(login()))
        fixture.library.release()
        do {
            _ = try await read.value
            XCTFail("Directory crossed the previous sign-in boundary")
        } catch NativeRequestError.stale {}
    }

    @MainActor
    func testAccountOriginLoginAndServerUUIDChangesDoNotOfferPriorFramesOrSearch() async throws {
        let firstLogin = login()
        let generation = try XCTUnwrap(firstLogin.loginGeneration)
        for other in [
            login(account: id(0xbac), generation: generation),
            login(server: "https://other.test", generation: generation),
            login(serverID: id(0x123), generation: generation),
            login(generation: generation, device: UUID()),
            login(generation: generation, registration: UUID()),
            login(),
        ] {
            let store = ShellMemoryStore()
            let fixture = CorpusDataFixture()
            await fixture.ready(firstLogin)
            let old = shell(store, fixture)
            old.follow(ShellSessionPhase(.ready(firstLogin)))
            old.select(.search)
            XCTAssertTrue(old.changeEnvelope { $0.searchQuery = "sensitive" })
            XCTAssertTrue(old.open(.detail(item: episode)))
            await fixture.ready(other)
            let current = shell(store, fixture)
            current.follow(ShellSessionPhase(.ready(other)))
            await current.settle()
            XCTAssertEqual(current.view.destination, .home)
            XCTAssertEqual(current.view.depth, 1)
            XCTAssertEqual(current.envelope?.searchQuery, "")
            XCTAssertTrue(fixture.json.requests.isEmpty)
            do {
                _ = try await fixture.data.features.resolveContent(.media(episode), for: firstLogin)
                XCTFail("Reused the prior incoming navigation identity")
            } catch NativeRequestError.stale {}
        }
    }

    @MainActor
    func testAccessChangesInvalidateAnInflightReadWithTheSameNavigationAuthority() async throws {
        let fixture = CorpusDataFixture()
        let identity = login()
        let store = ShellMemoryStore()
        await fixture.ready(identity)
        let phase = ShellSessionPhase(.ready(identity))
        let first = shell(store, fixture)
        first.follow(phase)
        first.select(.libraries)
        XCTAssertTrue(first.open(.detail(item: episode)))
        let shell = shell(store, fixture)
        fixture.json.held = [path]
        fixture.json.answer(path, try answer([3]))
        shell.follow(phase)
        for _ in 0..<1_000 where fixture.json.waitingCount == 0 { await Task.yield() }
        XCTAssertEqual(fixture.json.waitingCount, 1)
        let changed = login(policy: 8, permitted: [CorpusSession.movies], generation: try XCTUnwrap(identity.loginGeneration))
        await fixture.ready(changed)
        shell.follow(ShellSessionPhase(.ready(changed)))
        fixture.json.release()
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.depth, 1)
        XCTAssertEqual(shell.view.destination, .libraries)
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertFalse(shell.open(.detail(item: episode)))
        XCTAssertNil(shell.title(of: shell.view.top))
    }

    @MainActor
    func testSuspensionHidesPrivateViewsAndOnlyAReverifiedLoginCanResume() async throws {
        let fixture = CorpusDataFixture()
        let identity = login()
        let phase = ShellSessionPhase(.ready(identity))
        let store = ShellMemoryStore()
        await fixture.ready(identity)
        let shell = shell(store, fixture)
        shell.follow(phase)
        let key = id(0xb1)
        shell.select(.collections)
        XCTAssertTrue(shell.open(.collectionMembers(collection: key), title: "Private list"))
        let frame = shell.view.top
        fixture.data.follow(.failed(.unavailable(server: identity.authority.server, cause: .unreachable,
                                                cachedContent: false, retryAtUS: nil)))
        shell.suspendAccess()
        XCTAssertNil(shell.scope)
        XCTAssertNil(shell.envelope)
        XCTAssertNil(shell.title(of: frame))
        XCTAssertEqual(shell.view.destination, .home)
        fixture.json.answer(collections, corpus: ClientCoreCorpus.collectionDirectory)
        await fixture.ready(identity)
        shell.follow(phase)
        await shell.settle()
        XCTAssertEqual(shell.view.top.surface, .collectionMembers(collection: key))
        let scope = try XCTUnwrap(shell.scope?.storeScope)
        shell.suspendAccess()
        shell.follow(.signedOut)
        for slot in ShellStoreSlot.allCases { XCTAssertNil(store.read(slot, scope: scope)) }
        shell.follow(phase)
        await shell.settle()
        XCTAssertEqual(shell.view.destination, .home)
        XCTAssertEqual(fixture.json.count(collections), 1)
    }

    @MainActor
    func testAFullRestoreBatchDeduplicatesAndRejectsAPartialSecondAnswer() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let data = fixture.data
        let session = try XCTUnwrap(data.featureSession)
        data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        let keys = (1...64).map { ContentId(kind: .movie, mediaId: id(0x500 + $0)) }
        func missing(_ items: ArraySlice<ContentId>) throws -> NativeResponse {
            var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body) as? [String: Any])
            var data = try XCTUnwrap(envelope["data"] as? [String: Any])
            let template = try XCTUnwrap((data["items"] as? [[String: Any]])?.first)
            data["items"] = items.map { item -> [String: Any] in
                var row = template
                row["media_id"] = ["Movie": item.mediaId]
                return row
            }
            envelope["data"] = data
            return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope))
        }
        fixture.json.answer(path, try missing(keys.prefix(50)), try missing(keys.suffix(14)))
        let resolved = try await data.resolve(keys + keys, in: session)
        XCTAssertTrue(resolved.isEmpty)
        XCTAssertEqual(fixture.json.count(path), 2)
        fixture.json.answer(path, try missing(keys.prefix(50)), try missing(keys.suffix(13)))
        do {
            _ = try await data.resolve(keys, in: session)
            XCTFail("Partial batch was mistaken for deletion")
        } catch ResponseError.Malformed {}
        XCTAssertEqual(fixture.json.count(path), 4)
    }
}
