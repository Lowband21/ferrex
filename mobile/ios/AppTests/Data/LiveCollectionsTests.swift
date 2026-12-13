import Foundation
import XCTest
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient

final class LiveCollectionsTests: XCTestCase {
    private let directory = "api/v1/collections"
    private let references = "api/v1/media/references:resolve"
    private var collection: String { LibraryFixtures.id(0xb1) }

    private func batch(_ numbers: [Int]) throws -> NativeResponse {
        var root = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body) as? [String: Any])
        var data = try XCTUnwrap(root["data"] as? [String: Any])
        var rows = try XCTUnwrap(data["items"] as? [[String: Any]])
        // The collection holds the series the Search response hydrates.
        let search = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.searchSeries.body) as? [String: Any])
        let groups = try XCTUnwrap((search["data"] as? [String: Any])?["groups"] as? [[String: Any]])
        let card = try XCTUnwrap(groups.first?["card"] as? [String: Any])
        rows[1] = ["media_id": try XCTUnwrap(card["media_id"]), "library_id": CorpusSession.shows,
                   "reference": try XCTUnwrap(card["media"])]
        data["items"] = numbers.map { rows[$0] }
        root["data"] = data
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
    }

    @MainActor
    func testEmptyFilteredDirectoryPageStillFindsALaterVisibleCollection() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let first = NativeResponse(status: 200, body: Data(#"{"status":"success","data":{"collections":[],"page":{"limit":250,"next_cursor":"250","total":2}}}"#.utf8))
        var root = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.collectionDirectory.body) as? [String: Any])
        var data = try XCTUnwrap(root["data"] as? [String: Any])
        data["page"] = ["limit": 250, "total": 252]
        root["data"] = data
        let last = NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
        fixture.json.answer(directory, first, last)
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let visible = try await features.directory(in: session)
        XCTAssertEqual(visible.map(\.title), ["Weekend"])
        XCTAssertEqual(fixture.json.paths(), [directory, directory])
    }

    @MainActor
    func testNormalMembersAreResolvedBeforeReturningTitlesAndUnavailableMetadataIsWithheld() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        fixture.json.answer(directory, corpus: ClientCoreCorpus.collectionDirectory)
        fixture.json.answer(directory + "/" + collection + "/items", corpus: ClientCoreCorpus.collectionItems)
        fixture.json.answer(references, try batch([0, 1, 2]))
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let headers = try await features.directory(in: session)
        XCTAssertEqual(headers.map(\.title), ["Weekend"])
        let rows = try await features.members(of: XCTUnwrap(headers.first), in: session)
        XCTAssertEqual(rows.map(\.title), [nil, "Winter", "Season 1", nil])
        XCTAssertEqual(rows[2].route?.series, rows[1].route?.media)
        XCTAssertNil(rows[3].route)
        XCTAssertEqual(fixture.json.count(references), 1)
    }

    @MainActor
    func testParsedMediaRequiresTheCurrentIdentityAndNeverRedirectsAnOldLibraryHint() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let identity = CorpusSession.identity()
        let features = fixture.data.features
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        let key = ItemKey(kind: .episode, media: LibraryFixtures.id(0x401), series: nil, library: nil)
        fixture.json.answer(references, try batch([3]))
        let result = try await features.resolveContent(.media(key), for: identity)
        guard case .detail(let item) = result else { return XCTFail("No detail") }
        XCTAssertEqual(item.library, CorpusSession.shows)
        XCTAssertEqual(item.series, LibraryFixtures.id(0x201))
        let wrong = ItemKey(kind: .episode, media: key.media, series: nil, library: CorpusSession.movies)
        let moved = try await features.resolveContent(.media(wrong), for: identity)
        XCTAssertNil(moved)
        let revoked = CorpusSession.identity(policy: 8, permitted: [CorpusSession.movies])
        fixture.data.follow(.ready(revoked))
        let denied = try await features.resolveContent(.media(item), for: revoked)
        XCTAssertNil(denied)
        do {
            _ = try await features.resolveContent(.media(key), for: identity)
            XCTFail("Accepted a withdrawn identity")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(fixture.json.count(references), 2)
    }

    @MainActor
    func testCollectionDeletionNeedsACompleteDirectoryWhenDetailRouteIsMissing() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let identity = CorpusSession.identity()
        let target = ClientContentTarget.collection(try XCTUnwrap(BrowseID(collection)))
        do {
            _ = try await features.resolveContent(target, for: identity)
            XCTFail("Two unavailable routes cannot prove deletion")
        } catch ResponseError.NotFound {}
        fixture.json.answer(directory, corpus: ClientCoreCorpus.collectionDirectory)
        let visible = try await features.resolveContent(target, for: identity)
        XCTAssertEqual(visible, .collectionMembers(collection: collection))
        let held = ClientContentTarget.collection(try XCTUnwrap(BrowseID(LibraryFixtures.id(0xb2))))
        let hidden = try await features.resolveContent(held, for: identity)
        XCTAssertNil(hidden)
        let missing = ClientContentTarget.collection(try XCTUnwrap(BrowseID(LibraryFixtures.id(0xb3))))
        let gone = try await features.resolveContent(missing, for: identity)
        XCTAssertNil(gone)
    }
}
