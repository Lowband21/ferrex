import SwiftUI
import UIKit
import XCTest
import FerrexConnectFfi
import FerrexFoundation
@testable import FerrexClient

final class CollectionBuilderLayoutTests: XCTestCase {
    @MainActor
    func testLookupAndDraftSurfacesFitCompactAndLargeTypeWindowsThroughReview() async throws {
        let data = CorpusDataFixture()
        await data.ready()
        let features = data.data.features
        let session = try XCTUnwrap(data.data.featureSession)
        let images = BrowseFixtureImages()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let navigator = PhoneShellBrowseNavigator(shell: shell)
        let service = BrowseFixtureSearch()
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), search: service, images: images)
        store.bind(BrowseFixture.authority())
        let search = try XCTUnwrap(store.search)
        let builder = CollectionBuilderModel(service: service)
        let content = CollectionBuilder(model: builder, features: features, session: session, images: images, navigator: navigator)
        let lookup = MediaSearchScreen(store: store, model: search, navigator: navigator)
        try await draw(lookup, "ios-search")
        try await draw(lookup, "ios-search-large", width: 320, text: .accessibility2)
        let writer = LiveAuthoringTests.Recorder()
        features.collectionWriter = writer
        store.features = features
        let directory = "api/v1/collections"
        data.json.answer(directory, NativeResponse(status: 200, body: Data(
            #"{"status":"success","data":{"collections":[],"page":{"limit":250,"total":0}}}"#.utf8)))
        let root = CollectionsRoot(collection: nil).environment(store).environment(shell)
        try await draw(root, "ios-collections")
        XCTAssertTrue(features.canSaveCollections)
        XCTAssertFalse(features.builder.presented)
        XCTAssertEqual(data.json.paths(), [directory])
        try await draw(content, "ios-idea")
        try await draw(content, "ios-idea-large", width: 320, text: .accessibility2, needsScroll: true)
        let picks = (1...12).map { number in
            DraftPick(route: BrowseDetailRoute(kind: .movie, media: BrowseFixture.id(number), library: BrowseFixture.movies.id),
                      title: number == 1 ? "The Harbour at Dusk" : "Seaside Stories, Part \(number)", subtitle: "Movie · 2017",
                      facts: ["Mystery", "Drama"], interpretation: "An isolated coastal community and an investigator with a secret.")
        }
        service.discoverAnswer = { idea in
            .ready(CollectionDraft(query: idea, picks: picks, coverage: "12 titles", reviewID: UUID()))
        }
        builder.idea = "Quiet mysteries set by the sea"
        service.progress = BuilderProgress(sequence: 7, state: "Building collection", total: "Total 18s elapsed", stages: [
            BuilderStage(title: "Your idea", status: "Finished · 3s", details: nil, reported: true, active: false, finished: true),
            BuilderStage(title: "Library review", status: "Active · 15s", details: "Retries: 1", reported: true, active: true, finished: false),
            BuilderStage(title: "Title selection", status: "Not reported", details: nil, reported: false, active: false, finished: false)
        ], cancelling: false)
        service.holdNext = true
        let running = Task { await builder.build() }
        let held = await BrowseFixture.settle { service.heldCount == 1 }
        XCTAssertTrue(held)
        defer { service.releaseHeld() }
        try await draw(content, "ios-progress")
        try await draw(content, "ios-progress-wide", width: 744)
        service.answer = { request in
            BrowseFixture.page(request.text, [BrowseFixture.result(1, "The Harbour at Dusk"),
                                              BrowseFixture.result(2, "Harbour Lights")])
        }
        search.editQuery("Harbour")
        await search.runPendingSearch()
        try await draw(lookup, "ios-matches")
        XCTAssertEqual(search.state.entries.count, 2)
        XCTAssertTrue(builder.building)
        service.releaseHeld()
        await running.value
        try await draw(content, "ios-review", needsScroll: true)
        try await draw(content, "ios-large-text", width: 320, text: .accessibility2, needsScroll: true)
        builder.toggle(picks[2])
        builder.reviewSave()
        builder.title = "Seaside mysteries"
        try await draw(content, "ios-save", width: 744, needsScroll: true)
        try await draw(content, "ios-save-large", width: 320, text: .accessibility2, needsScroll: true)
        XCTAssertEqual(builder.count, 11)
        XCTAssertEqual(service.discoveries, [builder.idea])
        XCTAssertEqual(service.requests.map(\.text), ["Harbour"])
        XCTAssertTrue(writer.accepted.isEmpty)
        XCTAssertNil(builder.submission)
    }

    @MainActor
    private func draw(_ content: some View, _ name: String, width: CGFloat = 360, text: DynamicTypeSize = .large,
                      needsScroll: Bool = false) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(x: 0, y: 0, width: width, height: 720)
        let host = UIHostingController(rootView: content.environment(\.dynamicTypeSize, text).preferredColorScheme(.dark))
        let parent = UIViewController()
        window.rootViewController = parent
        window.isHidden = false
        parent.addChild(host)
        host.view.frame = CGRect(x: 0, y: 0, width: width, height: 720)
        parent.view.addSubview(host.view)
        host.didMove(toParent: parent)
        defer { window.isHidden = true }
        for _ in 0..<12 {
            await Task.yield()
            host.view.setNeedsLayout()
            host.view.layoutIfNeeded()
        }
        let view = try XCTUnwrap(host.view)
        XCTAssertEqual(view.bounds.width, width, accuracy: 1, name)
        XCTAssertGreaterThan(view.bounds.height, 0, name)
        if needsScroll {
            func scrollViews(_ view: UIView) -> [UIScrollView] {
                if let scroll = view as? UIScrollView { return [scroll] }
                return view.subviews.flatMap { scrollViews($0) }
            }
            let scroll = try XCTUnwrap(scrollViews(view).first, name)
            XCTAssertGreaterThan(scroll.contentSize.height, scroll.bounds.height, name)
            XCTAssertLessThanOrEqual(scroll.contentSize.width, scroll.bounds.width + 1, name)
        }
    }
}
