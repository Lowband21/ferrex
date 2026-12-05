import SwiftUI
import UIKit
import XCTest
import FerrexPresentationCore
@testable import FerrexClient

/// An offline image source: solid images for known keys, nothing otherwise.
@MainActor
final class FixtureDetailImageSource: DetailImageSource {
    let colors: [String: UIColor]
    private(set) var requests: [DetailImageRef] = []

    init(_ colors: [String: UIColor]) {
        self.colors = colors
    }

    func image(for ref: DetailImageRef, size: CGSize, scale: CGFloat) async -> UIImage? {
        requests.append(ref)
        guard let color = colors[ref.key], size.width > 0, size.height > 0 else { return nil }
        let format = UIGraphicsImageRendererFormat()
        format.scale = scale
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            color.setFill()
            context.fill(CGRect(origin: .zero, size: size))
        }
    }
}

/// Artwork through the protocol-typed source, the environment that carries
/// it, and the pages rendering on fixtures.
final class DetailArtworkTests: XCTestCase {
    private typealias F = DetailFixtures

    @MainActor
    func testFixtureImageSourceResolvesKnownArtworkAtTheRequestedScale() async throws {
        let source = FixtureDetailImageSource(["movie-poster": .systemTeal])
        let poster = await source.image(for: F.moviePoster, size: CGSize(width: 20, height: 30), scale: 2)
        let image = try XCTUnwrap(poster)
        XCTAssertEqual(image.size, CGSize(width: 20, height: 30))
        XCTAssertEqual(image.scale, 2)
        let missing = await source.image(for: DetailImageRef(key: "unknown", role: .profile),
                                         size: CGSize(width: 20, height: 20), scale: 2)
        XCTAssertNil(missing, "Missing art is a placeholder, not an error")
        XCTAssertEqual(source.requests.map(\.key), ["movie-poster", "unknown"])
    }

    @MainActor
    func testTheEnvironmentCarriesTheDetailDependenciesToPages() {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)])
        let source = FixtureDetailImageSource([:])
        let environment = DetailEnvironment(services: harness.services, images: source)
        var values = EnvironmentValues()
        XCTAssertNil(values.ferrexDetail, "Without integration the page is the explicit unavailable state")
        values.ferrexDetail = environment
        XCTAssertTrue(values.ferrexDetail === environment)
        XCTAssertTrue(values.ferrexDetail?.images === source)
    }

    @MainActor
    func testDetailPagesRenderOnFixtures() async {
        let source = FixtureDetailImageSource(["series-backdrop": .darkGray, "series-poster": .gray])
        let records: [(ItemKey, DetailRecordLoad, DetailWatchSnapshot)] = [
            (F.movieItem, .loaded(.movie(F.movie), freshness: .fresh), F.movieInProgress),
            (F.seriesItem, .loaded(F.seriesRecord(), freshness: .staleOffline(message: "Cached")), F.seriesWatch),
            (F.movieItem, .loaded(.missing(title: "Gone", message: ""), freshness: .fresh), DetailWatchSnapshot()),
            (F.movieItem, .failed(message: "Server unreachable"), DetailWatchSnapshot()),
        ]
        for (item, load, watch) in records {
            let harness = DetailHarness([load], watch: watch)
            let model = harness.model(item)
            await model.load()
            let host = UIHostingController(rootView: DetailScreen(model: model, images: source))
            host.view.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
            host.view.layoutIfNeeded()
            XCTAssertEqual(host.view.bounds.width, 390)
        }
        let unavailable = UIHostingController(rootView: DetailPage(item: F.movieItem))
        unavailable.view.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        unavailable.view.layoutIfNeeded()
        XCTAssertEqual(unavailable.view.bounds.width, 390)
    }
}
