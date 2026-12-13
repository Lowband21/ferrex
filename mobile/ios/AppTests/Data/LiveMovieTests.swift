import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class LiveMovieTests: XCTestCase {
    @MainActor
    func testColdDetailDoesNotRequireAnArchiveOrAcceptAMovedTitle() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        let session = try XCTUnwrap(fixture.data.featureSession)
        let path = "api/v1/media/references:resolve"
        let body = NativeResponse(status: 200, body: ClientCoreCorpus.movieReference.body)
        fixture.json.answer(path, body, body)
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x110), series: nil, library: nil)
        let result = try await fixture.data.resolvedMovie(item, in: session)
        let detail = try XCTUnwrap(result)
        XCTAssertEqual(detail.library, CorpusSession.movies)
        XCTAssertEqual(detail.title, "Harbour")
        XCTAssertEqual(detail.file?.id, LibraryFixtures.id(0xf2))
        XCTAssertEqual(detail.file?.fileName, "harbour.mkv")
        XCTAssertEqual(detail.poster?.key, LibraryFixtures.id(0x910))
        XCTAssertEqual(detail.voteAverage, 7.5)
        let moved = ItemKey(kind: .movie, media: item.media, series: nil, library: CorpusSession.shows)
        let rejected = try await fixture.data.resolvedMovie(moved, in: session)
        XCTAssertNil(rejected)
        XCTAssertEqual(fixture.json.paths(), [path, path])
    }
}
