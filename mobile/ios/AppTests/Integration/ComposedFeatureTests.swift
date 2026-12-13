import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
import FerrexConnectFfi
@testable import FerrexClient

/// Exercise the app's session hook and its actual live sources. Neither
/// the restore reader nor the feature service is injected separately.
final class ComposedFeatureTests: XCTestCase {
    private let path = "api/v1/media/references:resolve"
    private var movie: ItemKey {
        ItemKey(kind: .movie, media: LibraryFixtures.id(0x110), series: nil, library: CorpusSession.movies)
    }

    @MainActor
    private func model(_ runtime: FakeSessionRuntime, _ fixture: CorpusDataFixture, _ store: ShellMemoryStore,
                       _ preferences: UserDefaultsPreferenceStore) -> ClientAppModel {
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        return ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: FixedClock(), shellStore: store, restoreReader: nil,
            preferences: preferences, makeData: { _ in fixture.data.makeClientData() }))
    }

    private func identity(_ generation: UUID, policy: Int64 = 7, movies: Bool = true) -> NativeSessionIdentity {
        let account = CorpusSession.identity(policy: policy, permitted: movies
            ? [CorpusSession.movies, CorpusSession.shows] : [CorpusSession.shows])
        return NativeSessionIdentity(authority: account.authority, access: account.access, deviceID: account.deviceID,
                                     deviceSessionID: account.deviceSessionID, loginGeneration: generation)
    }

    @MainActor
    func testHookRevalidatesANewProcessAndClearsContentOnAccessLoss() async throws {
        let suite = "ComposedFeatureTests." + UUID().uuidString
        let preferences = UserDefaultsPreferenceStore(suiteName: suite)
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let store = ShellMemoryStore()
        let generation = UUID()
        let original = identity(generation)
        do {
            let first = model(FakeSessionRuntime(state: .ready(original)), CorpusDataFixture(), store, preferences)
            first.start()
            first.shell.select(.libraries)
            XCTAssertTrue(first.shell.open(.detail(item: movie)))
            first.saveState()
        }

        let runtime = FakeSessionRuntime(state: .signedOut(server: LibraryFixtures.server, reason: .noSession))
        let fixture = CorpusDataFixture()
        fixture.json.answer(path, corpus: ClientCoreCorpus.movieReference)
        let app = model(runtime, fixture, store, preferences)
        app.start()
        XCTAssertNil(app.shell.scope)
        XCTAssertNil(app.account.accountBinding)
        XCTAssertTrue(fixture.json.requests.isEmpty)
        runtime.publish(.ready(original))
        await app.shell.settle()
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: movie))
        XCTAssertEqual(app.account.accountBinding?.login, generation)
        XCTAssertEqual(fixture.json.count(path), 1)
        let target = try await app.resolveContent(.media(movie), for: original)
        XCTAssertEqual(target, .detail(item: movie))
        XCTAssertEqual(fixture.json.count(path), 2)
        runtime.publish(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
        XCTAssertNil(app.shell.scope)
        XCTAssertNil(app.account.accountBinding)
        XCTAssertNil(fixture.data.features.session)
        XCTAssertEqual(app.shell.view.depth, 1)

        let narrowed = identity(generation, policy: 8, movies: false)
        runtime.publish(.ready(narrowed))
        await app.shell.settle()
        XCTAssertEqual(app.shell.view.depth, 1)
        XCTAssertEqual(app.shell.scope?.permittedLibraries, [CorpusSession.shows])
        let noLongerAllowed = try await app.resolveContent(.media(movie), for: narrowed)
        XCTAssertNil(noLongerAllowed)
        XCTAssertEqual(fixture.json.count(path), 2)
        XCTAssertTrue(fixture.json.requests.allSatisfy { $0.path == path })
    }

    @MainActor
    func testDifferentLoginOnSameDeviceRefusesOldTargetsAndPages() async throws {
        let suite = "ComposedFeatureTests." + UUID().uuidString
        let preferences = UserDefaultsPreferenceStore(suiteName: suite)
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let first = identity(UUID())
        let runtime = FakeSessionRuntime(state: .ready(first))
        let fixture = CorpusDataFixture()
        let app = model(runtime, fixture, ShellMemoryStore(), preferences)
        app.start()
        let mounted = try XCTUnwrap(app.session.contentKey)
        let session = try XCTUnwrap(fixture.data.features.session)
        XCTAssertTrue(app.shell.open(.detail(item: movie)))
        app.account.path = [.profile]
        app.saveState()
        let other = identity(UUID())
        runtime.publish(.ready(other))
        await app.shell.settle()
        XCTAssertEqual(app.account.accountBinding?.login, other.loginGeneration)
        XCTAssertNotEqual(try XCTUnwrap(app.session.contentKey), mounted)
        XCTAssertTrue(app.account.path.isEmpty)
        XCTAssertEqual(app.shell.view.depth, 1)
        XCTAssertNotEqual(fixture.data.features.session, session)
        do {
            _ = try await app.resolveContent(.media(movie), for: first)
            XCTFail("An old destination survived the login change")
        } catch NativeRequestError.stale {}
        XCTAssertTrue(fixture.json.requests.isEmpty)
    }
}
