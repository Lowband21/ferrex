import SwiftUI
import UIKit
import XCTest
import FerrexDesign
import FerrexConnectFfi
@testable import FerrexClient

final class LibraryCursorTests: XCTestCase {
    @MainActor
    func testContextualCardFactsLeaveThePosterAndWideHeightsAlone() throws {
        let original = BrowseCard(key: "title", title: "A long title with more than one line", subtitle: "2022",
                                  route: BrowseFixture.movieCards.first?.route,
                                  facts: BrowseCardFacts(year: "2022", runtimeMinutes: 103, genres: ["Drama"],
                                                         synopsis: "A story with enough words for a long description that takes several lines."))
        var changed = original
        changed.libraryMetadata = LibraryCardMetadata(
            sort: CatalogCardSort(field: .fileSize, value: 6_250_000_000),
            facts: CatalogCardFacts(series: false, year: 2022, availableSeasons: nil, numberOfSeasons: nil,
                                    runtimeMinutes: 103, ratingTenths: 84, contentRating: "PG-13",
                                    resolution: 1080, fileSize: 5_640_000_000, bitrate: 7_310_000))
        let data = try XCTUnwrap(changed.libraryMetadata)
        XCTAssertEqual(data.caption(wide: false, genres: [])?.primary, "6.25 GB · 2022")
        let wide = try XCTUnwrap(data.caption(wide: true, genres: ["Drama"]))
        XCTAssertEqual(wide.secondary, "1080p · 7.31 Mbps · Drama")
        XCTAssertEqual(LibraryCaption.variants(wide.primary).last, "6.25 GB")
        for size in [DynamicTypeSize.large, .xxxLarge, .accessibility1] {
            func image(_ card: BrowseCard, _ width: CGFloat, wide: Bool) throws -> UIImage {
                let rendered = Group {
                    if wide {
                        BrowseWideCard(card: card, images: BrowseFixtureImages(), open: {}, play: {})
                    } else {
                        BrowsePosterCard(card: card, images: BrowseFixtureImages(), open: {})
                    }
                }.environment(\.dynamicTypeSize, size).frame(width: width)
                return try XCTUnwrap(ImageRenderer(content: rendered).uiImage)
            }
            for (width, wide) in [(CGFloat(104), false), (160, false), (310, true), (414, true)] {
                let before = try image(original, width, wide: wide)
                let after = try image(changed, width, wide: wide)
                XCTAssertEqual(before.size.height, after.size.height, accuracy: 1, "\(size) \(width)")
                XCTAssertNotEqual(before.pngData(), after.pngData())
            }
        }
    }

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
        XCTAssertNotNil(cursor.flash)
        cursor.resumeScrolling()
        cursor.follow(index.group(at: 3), moving: true)
        XCTAssertTrue(cursor.scrolling)
        XCTAssertFalse(cursor.expanded)
        XCTAssertNil(cursor.flash)
        cursor.follow(index.group(at: 2), moving: true)
        XCTAssertEqual(cursor.active, 1)
        XCTAssertNil(cursor.flash)
        cursor.choose(1)
        XCTAssertNotNil(cursor.flash)
        XCTAssertFalse(cursor.scrolling)
        cursor.dragging = true
        cursor.collapse()
        XCTAssertTrue(cursor.expanded)
        cursor.endDrag()
        cursor.collapse()
        XCTAssertFalse(cursor.expanded)
        XCTAssertNil(cursor.flash)
    }

    @MainActor
    func testGrabbingInsideTheGridKeepsTheGroupAndCanStillReachEitherEnd() {
        let bounds = CGRect(x: 360 - LibraryGripArea.width, y: 0, width: LibraryGripArea.width, height: 640)
        let first = LibraryGripArea(center: 14)
        let middle = LibraryGripArea(center: 320)
        let last = LibraryGripArea(center: 626)
        // Start 45 points in from the edge. Swipe anywhere else on that
        // same column to keep scrolling the cards normally.
        XCTAssertTrue(first.path(in: bounds).contains(CGPoint(x: 315, y: 52)))
        XCTAssertTrue(middle.path(in: bounds).contains(CGPoint(x: 315, y: 294)))
        XCTAssertTrue(last.path(in: bounds).contains(CGPoint(x: 315, y: 588)))
        XCTAssertFalse(middle.path(in: bounds).contains(CGPoint(x: 315, y: 255)))
        XCTAssertTrue(middle.path(in: bounds).contains(CGPoint(x: 352, y: 255)))

        XCTAssertEqual(first.fraction(from: 52, to: 52, height: 640), 0)
        XCTAssertEqual(last.fraction(from: 588, to: 588, height: 640), 1)
        XCTAssertEqual(middle.fraction(from: 346, to: 346, height: 640), 0.5)
        XCTAssertEqual(middle.fraction(from: 346, to: 639, height: 640), 1, accuracy: 0.0001)
        XCTAssertEqual(middle.fraction(from: 294, to: 1, height: 640), 0, accuracy: 0.0001)
        // Tapping the lane away from the grip still jumps directly.
        XCTAssertEqual(first.fraction(from: 320, to: 320, height: 640), 0.5)
    }

    @MainActor
    func testLastGripReachesTheBottomBesideBackToTop() throws {
        let groups = try XCTUnwrap(LibraryGroupIndex(requestID: "edge", field: .title,
                                                     starts: [(0, "A"), (2, "L"), (3, "Q")], cards: BrowseFixture.movieCards))
        let cursor = LibraryCursor()
        func render() throws -> CGImage {
            let view = LibraryCursorRail(index: groups, cursor: cursor) { _ in }
                .frame(width: 360, height: 640).background(Color.black)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 1
            return try XCTUnwrap(renderer.cgImage)
        }
        let grip = LibraryGripArea(center: 626).path(in: CGRect(x: 312, y: 0, width: 48, height: 640))
        XCTAssertTrue(grip.contains(CGPoint(x: 352, y: 636)))
        XCTAssertTrue(grip.contains(CGPoint(x: 315, y: 600)))
        XCTAssertFalse(grip.contains(CGPoint(x: 310, y: 600)))
        let thumb = CGRect(x: 344, y: 612, width: 16, height: 28)
        let shortcut = CGRect(x: 264, y: 576, width: 48, height: 48)
        let start = try render()
        cursor.follow(2, moving: true)
        let scrolled = try render()
        XCTAssertNotEqual(try region(scrolled, thumb), try region(start, thumb))
        cursor.choose(2)
        let expanded = try render()
        XCTAssertNotEqual(try region(expanded, thumb), try region(start, thumb))
        XCTAssertEqual(try region(expanded, shortcut), try region(start, shortcut))

        // In the middle, the new tab reaches the handle across the gap
        // where a detached panel would have left only the page background.
        cursor.choose(1)
        let neck = CGRect(x: 337, y: 316, width: 6, height: 8)
        XCTAssertNotEqual(try region(render(), neck), try region(start, neck))
    }

    @MainActor
    func testAccountWallpaperStaysInsideTheOpenedLabel() throws {
        let look = FerrexLook.current
        let previous = look.picture
        defer { look.show(picture: previous) }

        func render() throws -> CGImage {
            let view = LibraryThumb(width: 108, above: 1, below: 1, neck: 0,
                                    scale: 1, fraction: 0.5, start: nil)
                .frame(width: 119, height: 168)
                .background(Color.black)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 1
            return try XCTUnwrap(renderer.cgImage)
        }
        let picture = UIGraphicsImageRenderer(size: CGSize(width: 96, height: 64)).image { context in
            UIColor.systemPink.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 96, height: 64))
        }
        look.show(picture: nil)
        let plain = try render()
        look.show(picture: FerrexDecodedImage(cgImage: try XCTUnwrap(picture.cgImage)))
        let painted = try render()
        let center = CGRect(x: 22, y: 74, width: 45, height: 20)
        let neighbor = CGRect(x: 35, y: 10, width: 70, height: 25)
        XCTAssertNotEqual(try region(painted, center), try region(plain, center))
        XCTAssertEqual(try region(painted, neighbor), try region(plain, neighbor))
        look.show(picture: nil)
        XCTAssertEqual(try region(render(), center), try region(plain, center))
    }

    @MainActor
    func testSingleGroupSeeksWithinItsMembersWithoutFlashingEveryRow() throws {
        let index = try XCTUnwrap(LibraryGroupIndex(requestID: "single", field: .lastWatched,
                                                    starts: [(0, "Never")], cards: BrowseFixture.movieCards))
        let cursor = LibraryCursor()
        cursor.follow(0, moving: true, stop: 1)
        XCTAssertNil(cursor.flash)
        cursor.choose(0, stop: 1)
        cursor.dragging = true
        let pulse = try XCTUnwrap(cursor.flash)
        let stop = index.destination(1)
        XCTAssertEqual(index.position(for: stop), 3)
        cursor.choose(index.ordinal(for: stop), stop: stop)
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

    @MainActor
    func testTheHeaderUsesOnlySpareSpaceForTheScrollingGroup() async throws {
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        await store.library.loadIfNeeded()
        func header(_ label: String?) throws -> CGImage {
            let view = LibraryHeader(model: store.library, browser: nil,
                                     personalLayout: .constant(nil), scrollGroup: label) { _ in }
                .frame(width: 390)
                .environment(\.dynamicTypeSize, .large)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 1
            return try XCTUnwrap(renderer.cgImage)
        }
        func pixels(_ image: CGImage, from x: Int, width: Int) throws -> Data {
            let strip = try XCTUnwrap(image.cropping(to: CGRect(x: x, y: 0, width: width, height: image.height)))
            return try XCTUnwrap(UIImage(cgImage: strip).pngData())
        }
        let idle = try header(nil)
        let scrolling = try header("S")
        XCTAssertEqual(idle.height, scrolling.height)
        XCTAssertNotEqual(try pixels(idle, from: 100, width: 110), try pixels(scrolling, from: 100, width: 110))
        XCTAssertEqual(try pixels(idle, from: 0, width: 100), try pixels(scrolling, from: 0, width: 100))
        XCTAssertEqual(try pixels(idle, from: 210, width: 180), try pixels(scrolling, from: 210, width: 180))

        // Never leave an ellipsis or a clipped label between the controls.
        func narrow(_ label: String?) throws -> Data {
            let view = LibraryGroupHint(label: label)
                .frame(width: 34, height: 44)
                .frame(width: 160).background(Color.black)
                .environment(\.dynamicTypeSize, .xxxLarge)
            return try XCTUnwrap(ImageRenderer(content: view).uiImage?.pngData())
        }
        XCTAssertEqual(try narrow("120–134 min"), try narrow(nil))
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
            XCTAssertTrue(cursor.scrolling)
            XCTAssertFalse(cursor.expanded)
            XCTAssertNil(cursor.flash)
            XCTAssertLessThanOrEqual(scroll.contentSize.width, scroll.bounds.width + 1)
            try await Task.sleep(for: .milliseconds(800))
            XCTAssertFalse(cursor.scrolling)
            XCTAssertEqual(cursor.active, groups.groups.count - 1)
        }
    }

    @MainActor
    private func region(_ image: CGImage, _ rect: CGRect) throws -> Data {
        let crop = try XCTUnwrap(image.cropping(to: rect))
        return try XCTUnwrap(UIImage(cgImage: crop).pngData())
    }
}
