import SwiftUI
import UIKit
import XCTest
@testable import FerrexClient

final class LibraryCursorTests: XCTestCase {
    @MainActor
    func testSameRowAndBottomJumpsKeepTheChosenGroupUntilManualMovement() throws {
        let cards = BrowseFixture.movieCards
        let index = try XCTUnwrap(LibraryGroupIndex(requestID: "first", field: .title,
                                                    starts: [(0, "A"), (2, "L"), (3, "Q")], cards: cards))
        XCTAssertEqual(index.groups.map(\.members), [0..<2, 2..<3, 3..<4])
        XCTAssertEqual(index.position(of: cards[3].key), 3)
        XCTAssertEqual(index.destination(-1), 0)
        XCTAssertEqual(index.destination(0.5), 1)
        XCTAssertEqual(index.destination(1.2), 2)
        let cursor = LibraryCursor()
        cursor.choose(2)
        cursor.follow(index.group(at: 0), moving: true)
        XCTAssertEqual(cursor.active, 2)
        let pulse = try XCTUnwrap(cursor.flash)
        cursor.resumeScrolling()
        cursor.follow(index.group(at: 3), moving: true)
        XCTAssertEqual(cursor.flash, pulse)
        cursor.follow(index.group(at: 2), moving: true)
        XCTAssertEqual(cursor.active, 1)
        cursor.dragging = true
        cursor.collapse()
        XCTAssertTrue(cursor.expanded)
        cursor.endDrag()
        cursor.collapse()
        XCTAssertFalse(cursor.expanded)
        XCTAssertNil(cursor.flash)
    }

    @MainActor
    func testSingleGroupSeeksWithinItsMembersWithoutFlashingEveryRow() throws {
        let index = try XCTUnwrap(LibraryGroupIndex(requestID: "single", field: .lastWatched,
                                                    starts: [(0, "Never")], cards: BrowseFixture.movieCards))
        let cursor = LibraryCursor()
        cursor.follow(0, moving: true, stop: 1)
        let pulse = try XCTUnwrap(cursor.flash)
        let stop = index.destination(1)
        XCTAssertEqual(index.position(for: stop), 3)
        cursor.follow(index.ordinal(for: stop), moving: true, stop: stop)
        XCTAssertEqual(cursor.stop, 3)
        XCTAssertEqual(cursor.active, 0)
        XCTAssertEqual(cursor.flash, pulse)
    }

    @MainActor
    func testOnlyAnAdmittedQueryCanOwnTheCursor() async throws {
        let catalog = BrowseFixtureCatalog()
        catalog.answer = { query, _ in
            let cards = BrowseFixture.movieCards
            var page = LibraryQueryPage(query: query, counts: LibraryIndexCounts(total: cards.count, matched: cards.count),
                                        cards: cards)
            page.groupIndex = LibraryGroupIndex(requestID: query.sort.rawValue, field: query.sort,
                                                 starts: [(0, "A"), (1, "C")], cards: cards)
            return .success(page)
        }
        let store = BrowseStore(catalog: catalog, images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        await store.library.loadIfNeeded()
        store.library.selectSortField(.rating)
        XCTAssertEqual(store.library.currentPage?.groupIndex?.field, .title)
        await store.library.apply()
        XCTAssertEqual(store.library.currentPage?.groupIndex?.field, .rating)
        XCTAssertNil(LibraryGroupIndex(requestID: "legacy", field: .rating, starts: [], cards: BrowseFixture.movieCards))
        XCTAssertNil(LibraryGroupIndex(requestID: "bad", field: .rating, starts: [(0, "x"), (0, "y")], cards: BrowseFixture.movieCards))
    }

    /// Render both actual lazy grids at phone width. A programmatic scroll
    /// exercises the same position binding as dragging and VoiceOver scrolling.
    @MainActor
    func testTheNativeGridsFollowTheirVisibleOrderAndReachTheLastGroup() async throws {
        let cards = (1...72).map { BrowseFixture.card($0, in: BrowseFixture.movies, title: "Title \($0)") }
        let starts = [(0, "120–134 min"), (10, "105–119 min"), (34, "90–104 min"), (71, "75–89 min")]
        let groups = try XCTUnwrap(LibraryGroupIndex(requestID: "library:grid", field: .runtime, starts: starts, cards: cards))
        for layout in [BrowseLayout.posters, .wide] {
            let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
            let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
            let viewports = BrowseViewportRetention()
            let cursor = LibraryCursor()
            let grid = LibraryGrid(cards: cards, layout: layout, images: BrowseFixtureImages(),
                                   viewportKey: "library:grid", viewports: viewports, groupIndex: groups, cursor: cursor) { _ in
                XCTFail("Scrolling should not open a title")
            }
            let host = UIHostingController(rootView: grid.environment(\.dynamicTypeSize, layout == .wide ? .xxxLarge : .large))
            let parent = UIViewController()
            window.rootViewController = parent
            window.isHidden = false
            defer { window.isHidden = true }
            parent.addChild(host)
            host.view.frame = CGRect(x: 0, y: 0, width: 360, height: 720)
            parent.view.addSubview(host.view)
            host.didMove(toParent: parent)
            func layoutFrames() async {
                for _ in 0..<12 {
                    await Task.yield()
                    host.view.setNeedsLayout()
                    host.view.layoutIfNeeded()
                }
            }
            func scrollView(_ view: UIView) -> UIScrollView? {
                if let scroll = view as? UIScrollView { return scroll }
                return view.subviews.lazy.compactMap { scrollView($0) }.first
            }
            await layoutFrames()
            let scroll = try XCTUnwrap(scrollView(host.view))
            XCTAssertGreaterThan(scroll.contentSize.height, scroll.bounds.height)
            XCTAssertEqual(cursor.active, 0)
            // A lazy grid can refine its estimated height after materializing
            // the final rows. Settle against the new size, like a real fling.
            for _ in 0..<3 {
                let bottom = scroll.contentSize.height + scroll.adjustedContentInset.bottom - scroll.bounds.height
                scroll.setContentOffset(CGPoint(x: 0, y: bottom), animated: false)
                await layoutFrames()
            }
            XCTAssertGreaterThan(viewports.viewport(for: "library:grid")?.index ?? -1, 34)
            XCTAssertEqual(cursor.active, groups.groups.count - 1)
            XCTAssertTrue(cursor.expanded)
            XCTAssertLessThanOrEqual(scroll.contentSize.width, scroll.bounds.width + 1)
        }
    }
}
