import Foundation
import XCTest
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient

final class LiveReferenceTests: XCTestCase {
    private let path = "api/v1/media/references:resolve"

    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    private var items: [ContentId] {
        [ContentId(kind: .movie, mediaId: id(0x101)), ContentId(kind: .series, mediaId: id(0x202)),
         ContentId(kind: .season, mediaId: id(0x301)), ContentId(kind: .episode, mediaId: id(0x401))]
    }

    /// Select rows of the server-rendered answer to match a feature's batch.
    private func references(_ order: [Int]) throws -> NativeResponse {
        var root = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body) as? [String: Any])
        var data = try XCTUnwrap(root["data"] as? [String: Any])
        let rows = try XCTUnwrap(data["items"] as? [[String: Any]])
        data["items"] = order.map { index in
            rows[index]
        }
        root["data"] = data
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
    }

    @MainActor
    func testUnplacedDetailsCanOpenAnUncachedEpisodeWithoutSyncingTheSeriesArchive() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        fixture.json.answer(path, try references([3]), try references([0]))
        let records = LiveDetailRecords(data: fixture.data)
        let load = await records.record(for: ItemKey(kind: .episode, media: id(0x401), series: nil, library: nil))
        guard case .loaded(.episode(let item, _, _), _) = load else { return XCTFail("No episode") }
        XCTAssertEqual(item.title, "In Perpetuity")
        XCTAssertNil(fixture.data.repository.state.seriesAccessor)
        let deleted = await records.record(for: ItemKey(kind: .movie, media: id(0x101), series: nil, library: nil))
        guard case .loaded(.missing, _) = deleted else { return XCTFail("Deleted item was opened from cache") }
    }

    @MainActor
    func testResolutionDeduplicatesAndChecksLibraryAndParentHints() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        fixture.json.answer(path, corpus: ClientCoreCorpus.mediaReferences)
        let session = try XCTUnwrap(fixture.data.featureSession)
        let resolved = try await fixture.data.resolve(items + items, in: session)
        XCTAssertEqual(resolved.count, 2)
        XCTAssertNil(resolved[items[0]], "A cached movie does not override the authorized answer.")
        let route = try XCTUnwrap(resolved[items[3]])
        XCTAssertTrue(route.matches(ItemKey(kind: .episode, media: id(0x401), series: nil, library: nil)))
        XCTAssertFalse(route.matches(ItemKey(kind: .episode, media: id(0x401), series: id(0x202), library: nil)))
        XCTAssertFalse(route.matches(ItemKey(kind: .episode, media: id(0x401), series: nil, library: CorpusSession.movies)))
        XCTAssertEqual(route.detailRoute?.item, ItemKey(kind: .episode, media: id(0x401), series: id(0x201),
                                                        library: CorpusSession.shows))
        XCTAssertEqual(fixture.json.paths(), [path])
        let request = try XCTUnwrap(fixture.json.requests.first)
        XCTAssertEqual(request.evidence, [.reachability, .accessRefusal])
        XCTAssertEqual(request.maximumResponseBytes, 32 * 1024 * 1024)
        XCTAssertEqual(request.method, .post)
    }

    @MainActor
    func testLateBundleCannotOpenOrPopulateTheNextLoginsMemo() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let records = LiveDetailRecords(data: fixture.data)
        let key = ItemKey(kind: .episode, media: id(0x401), series: id(0x201), library: CorpusSession.shows)
        let fetch = "api/v1/libraries/\(CorpusSession.shows)/series-bundles:fetch"
        fixture.library.held = [fetch]
        let read = Task { await records.record(for: key) }
        await LibraryFixtures.settle { fixture.library.waitingCount == 1 }
        XCTAssertEqual(fixture.library.waitingCount, 1)
        let old = CorpusSession.identity()
        fixture.data.follow(.ready(NativeSessionIdentity(authority: old.authority, access: old.access,
                                                         deviceID: old.deviceID, deviceSessionID: old.deviceSessionID,
                                                         loginGeneration: UUID())))
        fixture.library.held = []
        fixture.library.release()
        guard case .failed = await read.value else { return XCTFail("An old login opened this episode") }
        guard case .loaded(.episode, _) = await records.record(for: key) else { return XCTFail("Fresh read failed") }
        XCTAssertEqual(fixture.library.count(fetch), 2)
    }

    @MainActor
    func testReplyCannotCrossAnInterruptionEvenWithTheSameGrant() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        fixture.json.answer(path, corpus: ClientCoreCorpus.mediaReferences)
        fixture.json.held = [path]
        let session = try XCTUnwrap(fixture.data.featureSession)
        let batch = items
        let read = Task { try await fixture.data.resolve(batch, in: session) }
        await LibraryFixtures.settle { fixture.json.waitingCount == 1 }
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.follow(.authenticating(server: LibraryFixtures.server))
        fixture.data.follow(.ready(CorpusSession.identity()))
        fixture.json.release()
        do {
            _ = try await read.value
            XCTFail("The old read published after a new ready interval.")
        } catch NativeRequestError.stale {}
    }
}
