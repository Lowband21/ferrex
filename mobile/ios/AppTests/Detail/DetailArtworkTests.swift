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
/// it, the pages rendering on fixtures, and the source under a title's genres.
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

    @MainActor
    func testTheSourceHasItsOwnLineAndIsNeverCut() async throws {
        var film = F.movie
        film.poster = nil
        let model = DetailHarness([.loaded(.movie(film), freshness: .fresh)]).model(F.movieItem)
        await model.load()
        let content = try XCTUnwrap(model.content)
        func height(_ from: PlaysFrom?, _ text: DynamicTypeSize = .large) -> CGFloat {
            let page = DetailIdentity(content: content, images: nil, playsFrom: from).dynamicTypeSize(text)
            return UIHostingController(rootView: page).sizeThatFits(in: CGSize(width: 288, height: 4_000)).height
        }
        for text in [DynamicTypeSize.large, .accessibility5] {
            let nothing = height(nil, text), line = height(PlaysFrom(words: "From Bob"), text)
            XCTAssertEqual(height(PlaysFrom(), text), nothing, "A file of this server says nothing")
            XCTAssertGreaterThan(line, nothing + 12)
            let long = PlaysFrom(words: "The films and series of my parents in Hamburg do not answer", isAway: true)
            XCTAssertGreaterThan(height(long, text), line + 12, "A long name goes on in the next line")
        }
    }

    @MainActor
    func testASourceThatDoesNotAnswerStandsOutUntilTheServerIsBackAndSaysMore() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        harness.records.sources = [PlaysFrom(words: "North TV does not answer", isAway: true), PlaysFrom(words: "From North TV")]
        let environment = DetailEnvironment(services: harness.services, images: FixtureDetailImageSource([:]))
        let screen = LookScreen(DetailPageHost(item: F.movieItem, environment: environment).preferredColorScheme(.dark))
        defer { screen.close() }
        /// Nothing else on this page is amber: much red and hardly any blue.
        func warnings() async -> Int {
            let pixels = await screen.still()
            return (0..<pixels.width * pixels.height).filter { at in
                let color = pixels.color(x: at % pixels.width, y: at / pixels.width)
                return color[0] > 130 && color[2] * 3 < color[0]
            }.count
        }
        await screen.settle()
        let away = await warnings()
        XCTAssertGreaterThan(away, 60)

        harness.readiness.readiness = Readiness(networkActions: false, networkMessage: "Reconnecting", substrate: true)
        await screen.settle(0.3)
        XCTAssertEqual(harness.records.asked.count, 1, "Nobody can ask now")
        harness.readiness.readiness = F.online
        await screen.settle(0.3)
        XCTAssertEqual(harness.records.asked.count, 2)
        let back = await warnings()
        XCTAssertLessThan(back, away / 4)
    }

    /// The server went away and came back while the page was open: what the
    /// page could not read is read again, without a tap.
    @MainActor
    func testAnOpenPageReadsAgainOnceTheServerIsBack() async {
        let harness = DetailHarness([.failed(message: "The server did not answer"), .loaded(.movie(F.movie), freshness: .fresh)],
                                    watch: F.movieInProgress)
        let environment = DetailEnvironment(services: harness.services, images: FixtureDetailImageSource([:]))
        let runtime = FakeSessionRuntime(state: .ready(SessionFixtures.identity()))
        let session = SessionModel(runtime: runtime)
        let screen = LookScreen(DetailPageHost(item: F.movieItem, environment: environment).environment(session))
        defer { screen.close() }
        await screen.settle(0.3)
        XCTAssertEqual(harness.records.requested, [F.movieItem])
        XCTAssertEqual(harness.watch.reads, 0)

        harness.watch.current = DetailWatchSnapshot(availability: .unavailable(message: "The server did not answer"))
        runtime.restore()
        await screen.settle(0.3)
        XCTAssertEqual(harness.records.requested, [F.movieItem, F.movieItem])
        XCTAssertEqual(harness.watch.reads, 1)

        // The title is there, but not how far it was watched.
        harness.watch.current = F.movieInProgress
        harness.records.sources = [PlaysFrom()]
        runtime.restore()
        await screen.settle(0.3)
        XCTAssertEqual(harness.watch.reads, 2)
        let read = (harness.records.requested.count, harness.records.asked.count)

        // Now everything was read: nothing is asked again, so a refused
        // question can't start the next round either.
        for _ in 0..<3 {
            runtime.restore()
            await screen.settle(0.1)
        }
        XCTAssertEqual(harness.watch.reads, 2)
        XCTAssertEqual(harness.records.requested.count, read.0)
        XCTAssertEqual(harness.records.asked.count, read.1)
    }

    /// The server is back before a question from the outage has failed: the
    /// late failure does not stay on the page.
    @MainActor
    func testAQuestionStillOnItsWayIsAskedAgainOnceTheServerIsBack() async {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)])
        let watch = DetailGatedWatch(DetailWatchSnapshot(availability: .unavailable(message: "The server did not answer")))
        let services = DetailServices(records: harness.records, watch: watch, playback: harness.playback,
                                      navigator: harness.navigator, readiness: harness.readiness, clock: FixedClock())
        let model = DetailPageModel(item: F.movieItem, services: services)
        watch.holdNextRead = true
        let late = Task { await model.load() }
        for _ in 0..<1_000 where !watch.readWaiting { await Task.yield() }
        XCTAssertTrue(watch.readWaiting)

        watch.settle(with: F.movieInProgress)
        await model.restored()
        let shown = model.storyActions
        XCTAssertNotNil(shown)
        watch.releaseRead()
        await late.value
        XCTAssertEqual(model.storyActions, shown)
    }
}
