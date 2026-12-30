import Foundation
import XCTest
import SwiftUI
import UIKit
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient

final class LiveConnectionsTests: XCTestCase {
    @MainActor
    func testReadingThenGoingBackInTheOpenSheetReloadsAndFitsAtLargeType() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(pagePath, answer())
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let trail = MediaConnections.Trail(origin: .init(person: 42))
        features.connectionTrails.set(shell.view.top.id, trail)
        let sheet = ConnectionsSheet(trail: trail, features: features, session: session, shell: shell,
                                     caller: shell.view.caller, images: BrowseFixtureImages(), close: {})
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        let parent = UIViewController()
        window.rootViewController = parent
        window.isHidden = false
        defer { window.isHidden = true }
        let host = UIHostingController(rootView: sheet.environment(\.dynamicTypeSize, .accessibility2))
        parent.addChild(host)
        host.view.frame = CGRect(x: 0, y: 0, width: 320, height: 640)
        parent.view.addSubview(host.view)
        host.didMove(toParent: parent)

        func scrollView(_ view: UIView) -> UIScrollView? {
            if let scroll = view as? UIScrollView, scroll.contentSize.height > 0 { return scroll }
            return view.subviews.lazy.compactMap { scrollView($0) }.first
        }
        func present(_ count: Int) async throws {
            for _ in 0..<100 {
                await Task.yield()
                host.view.setNeedsLayout()
                host.view.layoutIfNeeded()
                if fixture.json.paths().count >= count && scrollView(host.view) != nil { break }
            }
            XCTAssertEqual(fixture.json.paths(), Array(repeating: pagePath, count: count))
            let scroll = try XCTUnwrap(scrollView(host.view))
            XCTAssertLessThanOrEqual(scroll.contentSize.width, scroll.bounds.width + 1)
        }

        try await present(1)
        let frame = UIGraphicsImageRenderer(bounds: host.view.bounds).image { image in
            host.view.layer.render(in: image.cgContext)
        }
        let attachment = XCTAttachment(image: frame)
        attachment.name = "Connections at 320 points with larger text"
        attachment.lifetime = .keepAlways
        add(attachment)
        var next = trail.query
        next.view = "choose"
        trail.read(next)
        try await present(2)
        XCTAssertTrue(trail.back())
        try await present(3)
        fixture.data.follow(.ready(CorpusSession.identity(policy: 8)))
        XCTAssertNil(features.connectionTrails[shell.view.top.id])
    }

    @MainActor
    func testSelectionBelongsToItsFrame() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let features = fixture.data.features
        store.features = features
        let title = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertTrue(shell.open(.detail(item: title)))
        let caller = shell.view.caller
        fixture.json.answer(pagePath, answer())
        let trail = MediaConnections.Trail(origin: try XCTUnwrap(MediaConnections.Node.origin(.detail(title))))
        let page = try await features.connections(trail.query, in: XCTUnwrap(features.session))
        let route = try XCTUnwrap(page.groups.first?.items.first?.open?.route)
        features.connectionTrails.set(shell.view.top.id, trail)
        trail.selection = route
        XCTAssertTrue(shell.open(.detail(item: route.item), caller: caller))
        XCTAssertNil(features.connectionTrails[shell.view.top.id])
        shell.back(.system)
        XCTAssertTrue(shell.isCurrent(caller))
        XCTAssertEqual(features.connectionTrails[shell.view.top.id]?.selection, route)
        trail.read(try XCTUnwrap(page.actions.first?.request))
        XCTAssertNil(trail.selection)
    }

    @MainActor
    func testPosterAdmissionIsBoundToItsFrameGrantAndLibrary() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        shell.select(.home)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let features = fixture.data.features
        store.features = features
        let entry = try XCTUnwrap(ConnectionEntry(shell, store, route: .browse(.home)))
        let target = BrowseDetailRoute(kind: .movie, media: try XCTUnwrap(BrowseID(LibraryFixtures.id(0x101))),
                                       library: try XCTUnwrap(BrowseID(CorpusSession.movies)))
        let unavailable = BrowseDetailRoute(kind: .movie, media: target.media,
                                            library: try XCTUnwrap(BrowseID(LibraryFixtures.id(0x999))))
        entry.open(unavailable)
        XCTAssertNil(features.connectionTrails[shell.view.top.id])
        let cover = BrowseImageKey(iid: LibraryFixtures.id(0x600), category: .poster)
        let scene = BrowseImageKey(iid: LibraryFixtures.id(0x602), category: .backdrop)
        let backdropRef = DetailImageRef(key: scene.iid, role: .backdrop)
        XCTAssertEqual(backdropRef.connectionBackdrop, scene)
        XCTAssertNil(backdropRef.connectionCover)
        XCTAssertNil(MediaConnections.Trail(origin: .init(person: 42), backdrop: scene).backdrop)
        entry.open(target, cover: cover, backdrop: scene)
        let path = try XCTUnwrap(features.connectionTrails[shell.view.top.id])
        XCTAssertEqual(path.origin, MediaConnections.Node.origin(.detail(target.item)))
        XCTAssertEqual(path.cover, cover)
        XCTAssertEqual(path.backdrop, scene)
        let at = MediaConnections.Place(group: 2, item: 1, route: target)
        var next = path.query
        next.view = "credits"
        path.read(next, from: at)
        XCTAssertNil(path.place)
        XCTAssertEqual(path.cover, cover)
        XCTAssertEqual(path.backdrop, scene)
        let link = MediaConnections.Link(mediaId: ["Movie": try XCTUnwrap(BrowseID(LibraryFixtures.id(0x102)))],
                                         libraryId: target.library, seriesId: nil, seasonId: nil,
                                         posterIid: BrowseID(LibraryFixtures.id(0x601)))
        path.read(.init(source: .init(work: link.mediaId)), card: link)
        XCTAssertNotNil(path.cover)
        XCTAssertEqual(path.cover, link.poster)
        XCTAssertNil(path.backdrop)
        path.read(.init(source: .init(person: 42)), card: link)
        XCTAssertNil(path.cover)
        XCTAssertNil(path.backdrop)
        XCTAssertTrue(path.back())
        XCTAssertEqual(path.cover, link.poster)
        XCTAssertNil(path.backdrop)
        XCTAssertTrue(path.back())
        XCTAssertEqual(path.cover, cover)
        XCTAssertEqual(path.backdrop, scene)
        XCTAssertTrue(path.back())
        XCTAssertTrue(path.returning)
        XCTAssertEqual(path.place, at)
        entry.open(target)
        XCTAssertTrue(features.connectionTrails[shell.view.top.id] === path)
        shell.select(.libraries)
        entry.open(target)
        XCTAssertNil(features.connectionTrails[shell.view.top.id])
        let grid = try XCTUnwrap(ConnectionEntry(shell, store, route: .browse(.libraries)))
        fixture.data.follow(.ready(CorpusSession.identity(policy: 8)))
        grid.open(target)
        XCTAssertNil(features.connectionTrails[shell.view.top.id])
        XCTAssertTrue(fixture.json.requests.isEmpty)
    }

    @MainActor
    func testTwoPickEvidenceKeepsTheTitleAndTheWholeActionLabel() throws {
        let pick = MediaConnections.Node(work: ["Movie": try XCTUnwrap(BrowseID(LibraryFixtures.id(0x101)))])
        let other = MediaConnections.Node(work: ["Movie": try XCTUnwrap(BrowseID(LibraryFixtures.id(0x102)))])
        let left = MediaConnections.Query(source: pick, other: other, topic: "credit:one")
        let right = MediaConnections.Query(source: pick, other: other, topic: "credit:two")
        let card = MediaConnections.Card(title: "A third film", subtitle: "116 min", reasons: [
            "The Dunes · Part I · Ash Lane · Director", "After Hours · Rey Shore · Cast"
        ], open: nil, actions: [
            .init(label: "Ash Lane · Director", request: left), .init(label: "Rey Shore · Cast", request: right)
        ])
        XCTAssertEqual(card.evidenceSource(card.reasons[0]), "The Dunes · Part I")
        XCTAssertEqual(card.evidenceSource(card.reasons[1]), "After Hours")
        XCTAssertNil(card.evidenceSource("Part I · Cast"))
        XCTAssertNil(card.evidenceSource("Ash Lane · Director"))

        let original = MediaConnections.Trail(origin: pick)
        let place = MediaConnections.Place(group: 1, item: 2, route: nil)
        original.read(right, from: place)
        let firstVisit = original.visit
        original.read(left)
        XCTAssertNotEqual(original.visit, firstVisit)
        XCTAssertTrue(original.back())
        XCTAssertEqual(original.query, right)
        XCTAssertTrue(original.back())
        XCTAssertEqual(original.place, place)
        XCTAssertNil(original.query.topic)
    }

    @MainActor
    func testGuestCreditsCountEpisodes() {
        let totals = MediaConnections.Coverage(movies: 2, moviesWithCredits: 1, episodes: 6,
            episodesWithCredits: 2, episodesWithGuests: 1, series: 1, seriesWithCredits: 1)
        XCTAssertEqual(ConnectionCopy.episodeCredits(totals), "2/6 episodes · 1 with guest credits")
    }

    @MainActor
    func testCreditWordingRequiresTheExactCreditAndActionTarget() throws {
        func credit(_ title: String, _ detail: String) -> MediaConnections.Group {
            .init(kind: "credits", title: title, detail: detail, items: [], actions: [], interest: nil)
        }
        let direction = ConnectionCopy.heading(credit("Lisa Cholodenko · Director", "Shared credit"))
        XCTAssertEqual(direction?.lead, "Also directed by")
        XCTAssertEqual(direction?.title, "Lisa Cholodenko")
        var structured = credit("Ari · Director", "Shared credit")
        structured.shared = [.init(scope: "Shared with The Evening", facts: [
            .init(label: "Editor", value: "Ari · Jr. + Co.")])]
        XCTAssertEqual(ConnectionCopy.heading(structured)?.lead, "Also edited by")
        XCTAssertEqual(ConnectionCopy.heading(structured)?.title, "Ari · Jr. + Co.")
        XCTAssertNil(ConnectionCopy.heading(credit("Lisa Cholodenko · Director", "Two of four titles")))
        XCTAssertNil(ConnectionCopy.heading(credit("Unfamiliar job", "Shared credit")))
        let work = ["Movie": try XCTUnwrap(BrowseID(LibraryFixtures.id(0x101)))]
        let link = MediaConnections.Link(mediaId: work, libraryId: try XCTUnwrap(BrowseID(CorpusSession.movies)),
                                         seriesId: nil, seasonId: nil, posterIid: nil)
        let card = MediaConnections.Card(title: "Arrival", subtitle: "", reasons: [], open: link, actions: [])
        let exact = MediaConnections.Action(label: "Explore", request: .init(source: .init(work: work)))
        let other = MediaConnections.Action(label: "Explore", request: .init(source: .init(person: 42)))
        XCTAssertEqual(ConnectionCopy.action(exact, card: card), "Start from Arrival")
        XCTAssertEqual(ConnectionCopy.action(other, card: card), "Explore")
    }

    // ImageRenderer skips views with accessibility focus, including Turn over
    // and the credit on the reverse. Mount the same controls that the app shows.
    @MainActor
    private func hostedImage<V: View>(_ content: V, width: CGFloat, height: CGFloat = 3000) async -> UIImage {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        let parent = UIViewController()
        window.rootViewController = parent
        window.isHidden = false
        defer { window.isHidden = true }
        let host = UIHostingController(rootView: content.tint(ShellPalette.accent)
            .environment(\.colorScheme, .dark).ignoresSafeArea())
        parent.addChild(host)
        let size = host.sizeThatFits(in: CGSize(width: width, height: height))
        host.view.frame = CGRect(origin: .zero, size: size)
        parent.view.addSubview(host.view)
        host.didMove(toParent: parent)
        await Task.yield()
        host.view.setNeedsLayout()
        host.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(bounds: host.view.bounds, format: format).image { context in
            host.view.layer.render(in: context.cgContext)
        }
    }

    func testShortResumeMenuKeepsTheCaptionClearAndTracksOnlyTheVisibleActions() {
        let menu = PosterMenu(shape: .landscape, rows: PosterAction.allCases)
        let compact = CGSize(width: 208, height: 180)
        XCTAssertEqual(menu.visibleRows(in: compact), [.save, .connections])
        XCTAssertEqual(menu.height(in: compact), 117)
        XCTAssertEqual(menu.action(at: 0, in: compact), .save)
        XCTAssertEqual(menu.action(at: 59, in: compact), .connections)
        XCTAssertNil(menu.action(at: 117, in: compact))
        let readOnly = PosterMenu(shape: .landscape, rows: [.details, .connections])
        XCTAssertEqual(readOnly.action(at: 0, in: compact), .details)
        let regular = CGSize(width: 248, height: 205)
        XCTAssertEqual(menu.visibleRows(in: regular), PosterAction.allCases)
        XCTAssertEqual(menu.height(in: regular), 139.5)
        XCTAssertEqual(menu.action(at: 0, in: regular), .details)
        XCTAssertEqual(menu.action(at: 47, in: regular), .save)
        XCTAssertEqual(menu.action(at: 93, in: regular), .connections)
    }

    @MainActor
    func testPosterHoldTracksTheRowsOffEitherSideAndCancelsOutsideTheirHeight() {
        let menu = PosterMenu(shape: .portrait, rows: PosterAction.allCases)
        let area = CGSize(width: 124, height: 250)
        XCTAssertEqual(menu.height(in: area), 186)
        XCTAssertEqual(menu.action(at: 61, in: area), .details)
        XCTAssertEqual(menu.action(at: 62, in: area), .save)
        XCTAssertEqual(menu.action(at: 124, in: area), .connections)
        let start = CGPoint(x: 54, y: 42)
        var actions: [PosterAction] = []
        var preview: PosterAction?
        var turning = false
        var admitted = true
        let surface = PosterTouchSurface(menu: menu, current: { admitted },
                                        preview: { turning = $0; preview = $1 },
                                        tap: { XCTFail("A hold cannot tap the front") },
                                        perform: { actions.append($0) })
        let plane = PosterTouchSurface.Surface(surface)
        plane.frame = CGRect(origin: .zero, size: area)
        XCTAssertTrue(plane.gestureRecognizers?.contains { $0 is UILongPressGestureRecognizer } == true)
        plane.track(.began, at: start)
        XCTAssertTrue(turning)
        plane.track(.changed, at: CGPoint(x: 56, y: 45))
        XCTAssertNil(preview)
        plane.track(.ended, at: start)
        XCTAssertFalse(turning)
        XCTAssertTrue(actions.isEmpty)
        for end in [UIGestureRecognizer.State.cancelled, .failed, .ended] {
            plane.track(.began, at: start)
            plane.track(.changed, at: CGPoint(x: -50, y: 42))
            XCTAssertEqual(preview, .details)
            plane.track(.changed, at: CGPoint(x: 210, y: 97))
            XCTAssertEqual(preview, .save)
            plane.track(.changed, at: CGPoint(x: 230, y: 205))
            XCTAssertTrue(turning)
            XCTAssertNil(preview)
            plane.track(.changed, at: CGPoint(x: 245, y: 143))
            XCTAssertEqual(preview, .connections)
            plane.track(end, at: CGPoint(x: 251, y: 147))
            XCTAssertFalse(turning)
            XCTAssertNil(preview)
        }
        XCTAssertEqual(actions, [.connections])
        for y in [-10, 186, 230, 43] {
            plane.track(.began, at: start)
            plane.track(.changed, at: CGPoint(x: -130, y: 99))
            plane.track(.ended, at: CGPoint(x: -130, y: CGFloat(y)))
        }
        plane.track(.began, at: start)
        plane.track(.changed, at: CGPoint(x: -130, y: 99))
        admitted = false
        plane.track(.ended, at: CGPoint(x: -130, y: 99))
        XCTAssertFalse(turning)
        XCTAssertEqual(actions, [.connections])
    }

    @MainActor
    func testSavingFromTheReversePresentsAReviewForThisGrantAndNeverWrites() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        shell.select(.home)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let features = fixture.data.features
        store.features = features
        let writer = LiveAuthoringTests.Recorder()
        let entry = try XCTUnwrap(ConnectionEntry(shell, store, route: .browse(.home)))
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertFalse(entry.canSavePoster(item))
        features.collectionWriter = writer
        XCTAssertTrue(entry.canSavePoster(item))
        let blocked = ItemKey(kind: .movie, media: item.media, series: nil, library: LibraryFixtures.id(0x999))
        entry.savePoster(blocked, title: "Outside this library")
        XCTAssertNil(features.saveTarget)
        entry.savePoster(item, title: "Arrival")
        let staged = try XCTUnwrap(features.saveTarget)
        guard case .add(let target) = staged.intent else { return XCTFail("Expected the title, not a query") }
        XCTAssertEqual(target, item)
        XCTAssertFalse(entry.posterIsCurrent(item))
        entry.savePoster(item, title: "Arrival")
        XCTAssertEqual(features.saveTarget?.id, staged.id)
        features.saveTarget = nil
        shell.select(.libraries)
        entry.savePoster(item, title: "Arrival")
        XCTAssertNil(features.saveTarget)
        let grid = try XCTUnwrap(ConnectionEntry(shell, store, route: .browse(.libraries)))
        fixture.data.follow(.ready(CorpusSession.identity(policy: 9)))
        grid.savePoster(item, title: "Arrival")
        XCTAssertNil(features.saveTarget)
        XCTAssertTrue(writer.accepted.isEmpty)
    }

    @MainActor
    func testTurnedRowsFitTheHomeShelfAndCompactLibraryCell() async {
        let normal = LibraryGrid.posterWidths(for: .large)
        let large = LibraryGrid.posterWidths(for: .accessibility2)
        XCTAssertEqual(normal, 104...200)
        XCTAssertGreaterThan(large.lowerBound, normal.upperBound)
        for (bounds, type) in [(CGSize(width: 124, height: 250), DynamicTypeSize.large),
                               (CGSize(width: 242, height: 134), .large),
                               (CGSize(width: normal.lowerBound, height: 218), .large),
                               (CGSize(width: large.lowerBound, height: 420), .accessibility2),
                               (CGSize(width: large.upperBound, height: 508), .accessibility5)] {
            let menu = PosterMenu(shape: bounds.width > bounds.height ? .full : .portrait,
                                  rows: PosterAction.allCases)
            XCTAssertGreaterThanOrEqual(menu.height(in: bounds) / CGFloat(menu.rows.count), 44)
            let label = ConnectionPosterBack(menu: menu, selected: .connections).environment(\.dynamicTypeSize, type)
            let image = await hostedImage(label, width: bounds.width, height: bounds.height)
            XCTAssertEqual(image.size.width, bounds.width, accuracy: 1)
            XCTAssertEqual(image.size.height, bounds.height, accuracy: 1)
            let capture = XCTAttachment(image: image)
            capture.name = "Turned poster at \(Int(bounds.width)) points"
            capture.lifetime = .keepAlways
            add(capture)
        }
    }

    @MainActor
    func testPosterAndReverseFitAtPhoneAndAccessibilityWidths() async throws {
        let link = MediaConnections.Link(mediaId: ["Movie": try XCTUnwrap(BrowseID(LibraryFixtures.id(0x101)))],
            libraryId: try XCTUnwrap(BrowseID(CorpusSession.movies)), seriesId: nil, seasonId: nil, posterIid: nil)
        let request = MediaConnections.Query(source: .init(work: link.mediaId))
        let card = MediaConnections.Card(title: "A long title from the library", subtitle: "2016 · 116 min",
            reasons: ["Science Fiction", "Original music"], open: link,
            actions: [.init(label: "Explore", request: request)])
        let images = BrowseFixtureImages()
        for (width, size) in [(CGFloat(390), DynamicTypeSize.large), (CGFloat(320), .accessibility2)] {
            var frontHeight = 0
            for expanded in [false, true] {
                let view = VStack(alignment: .leading, spacing: 0) {
                    VStack(alignment: .leading, spacing: 8) {
                        ConnectionTitle(card: card, images: images, canTurn: true, expanded: expanded,
                                        turn: {}, details: {})
                    }
                    .padding(.vertical, 6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    if expanded {
                        ConnectionReverse(card: card, origin: "Another film", reason: "Shared director") {
                            ConnectionActions(choices: card.actions, context: card.title, card: card, read: { _ in })
                        }
                    }
                }
                .padding(16)
                .background { ConnectionBackdrop(scene: nil, images: images) }
                .foregroundStyle(ShellPalette.text)
                .environment(\.dynamicTypeSize, size)
                .fixedSize(horizontal: false, vertical: true)
                let image = await hostedImage(view, width: width)
                XCTAssertLessThanOrEqual(image.size.width, width + 1)
                XCTAssertGreaterThan(image.size.height, 150)
                if expanded {
                    XCTAssertGreaterThan(Int(image.size.height), frontHeight + 100)
                } else {
                    frontHeight = Int(image.size.height)
                }
                let capture = XCTAttachment(image: image)
                capture.name = "Connections \(Int(width)) \(expanded ? "reverse" : "front")"
                capture.lifetime = .keepAlways
                add(capture)
            }
        }
    }

    @MainActor
    func testSharedTeamAndOneFilmsOwnCreditStaySeparateAtLargeType() async throws {
        let json = """
        {"kind":"credits","title":"A team","detail":"Shared credit","actions":[],
         "shared":[{"scope":"Shared by the starting film and both matches","facts":[
             {"label":"Director","value":"Alex · Jr. + Co."},{"label":"Cast","value":"Devi Shore"}]}],
         "items":[{"title":"Blue Hour","subtitle":"Film","actions":[],"reasons":["Old caption"],
             "open":{"mediaId":{"Movie":"\(LibraryFixtures.id(0x101))"},"libraryId":"\(CorpusSession.movies)"},
             "evidence":[{"scope":"Also with The Signal","facts":[
                 {"label":"Director of Photography","value":"Sana Roy"}]}]},
             {"title":"Small Hours","subtitle":"Film","actions":[],"reasons":["Devi Shore · Cast"],
             "open":{"mediaId":{"Movie":"\(LibraryFixtures.id(0x102))"},"libraryId":"\(CorpusSession.movies)"}}]}
        """
        let group = try JSONDecoder().decode(MediaConnections.Group.self, from: Data(json.utf8))
        let primary = try XCTUnwrap(group.primary)
        XCTAssertEqual(primary.facts.map(\.label), ["Director", "Cast"])
        XCTAssertEqual(primary.facts.map(\.value), ["Alex · Jr. + Co.", "Devi Shore"])
        XCTAssertFalse(group.hasExplanation)
        let page = MediaConnections.Page(title: "The Signal", detail: "", actions: [], groups: [group],
            searchHint: nil, notice: nil,
            coverage: .init(movies: 3, moviesWithCredits: 3, episodes: 0, episodesWithCredits: 0,
                            episodesWithGuests: 0, series: 0, seriesWithCredits: 0),
            authority: MediaConnections.Grant(LibraryScope(CorpusSession.identity()).grant))
        let origin = MediaConnections.Node(work: ["Movie": try XCTUnwrap(BrowseID(LibraryFixtures.id(0x103)))])
        let inline = try XCTUnwrap(DetailMatches(page, for: origin, person: nil))
        XCTAssertEqual(inline.team?.facts.map(\.label), ["Director", "Cast"])
        XCTAssertEqual(inline.team?.facts.map(\.value), ["Alex · Jr. + Co.", "Devi Shore"])
        XCTAssertEqual(inline.films.count, 2)
        XCTAssertNil(DetailMatches(page, for: origin, person: 42)?.team)
        let second = try XCTUnwrap(group.items.last)
        XCTAssertNil(second.evidence)
        XCTAssertEqual(second.fallbackReasons(hasSharedFacts: false), ["Devi Shore · Cast"])
        XCTAssertTrue(second.fallbackReasons(hasSharedFacts: true).isEmpty)
        let first = try XCTUnwrap(group.items.first)
        XCTAssertTrue(first.fallbackReasons(hasSharedFacts: false).isEmpty)
        XCTAssertNotNil(first.open?.route)
        XCTAssertEqual(first.evidence?.first?.scope, "Also with The Signal")
        let images = BrowseFixtureImages()
        for (width, size) in [(CGFloat(390), DynamicTypeSize.large), (CGFloat(320), .accessibility2)] {
            let view = VStack(alignment: .leading, spacing: 10) {
                ConnectionHeading(group: group, index: 0, count: 2, title: "The Signal")
                ForEach(group.items.indices, id: \.self) { index in
                    ConnectionTitle(card: group.items[index], images: images, canTurn: true,
                                    expanded: false, turn: {}, details: {}, hasSharedFacts: group.primary != nil)
                }
            }
            .padding(16)
            .background(ShellPalette.canvas)
            .foregroundStyle(ShellPalette.text)
            .environment(\.dynamicTypeSize, size)
            .fixedSize(horizontal: false, vertical: true)
            let image = await hostedImage(view, width: width)
            XCTAssertLessThanOrEqual(image.size.width, width + 1)
            XCTAssertGreaterThan(image.size.height, 150)
            let capture = XCTAttachment(image: image)
            capture.name = "Shared team and separate credit at \(Int(width))"
            capture.lifetime = .keepAlways
            add(capture)
        }
    }

    private func gray(_ image: CGImage, at y: Int) throws -> UInt8 {
        let sample = try XCTUnwrap(image.cropping(to: CGRect(x: 42, y: y, width: 1, height: 1)))
        let context = try XCTUnwrap(CGContext(data: nil, width: 1, height: 1, bitsPerComponent: 8,
                                              bytesPerRow: 1, space: CGColorSpaceCreateDeviceGray(),
                                              bitmapInfo: CGImageAlphaInfo.none.rawValue))
        context.draw(sample, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        return try XCTUnwrap(context.data).load(as: UInt8.self)
    }

    @MainActor
    func testCreditGlassTintsOnlyTheBackdropAndRespectsOpaqueRendering() throws {
        func render(_ background: Color, opaque: Bool) throws -> CGImage {
            let view = CreditGlass.surface(opaque: opaque)
                .frame(width: 90, height: 90)
                .background(background)
                .overlay { Color.white.frame(width: 24, height: 16) }
                .environment(\.colorScheme, .dark)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 1
            return try XCTUnwrap(renderer.cgImage)
        }
        let dark = try render(.black, opaque: false)
        let bright = try render(.white, opaque: false)
        let transmission = try Int(gray(bright, at: 24)) - Int(gray(dark, at: 24))
        XCTAssertTrue((40...210).contains(transmission))
        XCTAssertGreaterThan(try gray(dark, at: 45), 250)
        XCTAssertEqual(try gray(dark, at: 45), try gray(bright, at: 45))
        XCTAssertEqual(try gray(render(.black, opaque: true), at: 24),
                       try gray(render(.white, opaque: true), at: 24))
    }

    @MainActor
    func testCreditDrawerRevealsTheTopWithoutShrinkingThePoster() throws {
        let now = Date()
        for end: CGFloat in [0, 120] {
            XCTAssertNil(CreditDrawer.Travel(from: 120 - end, to: end, now: now, reduced: true))
        }
        let opening = try XCTUnwrap(CreditDrawer.Travel(from: 0, to: 120, now: now, reduced: false))
        let turn = now.addingTimeInterval(opening.duration / 3)
        let partial = opening.height(at: turn)
        XCTAssertGreaterThan(partial, 0)
        XCTAssertLessThan(partial, 120)
        let closing = try XCTUnwrap(CreditDrawer.Travel(from: partial, to: 0, now: turn, reduced: false))
        XCTAssertEqual(closing.height(at: turn), partial)
        let again = turn.addingTimeInterval(closing.duration / 2)
        let edge = closing.height(at: again)
        XCTAssertGreaterThan(edge, 0)
        XCTAssertLessThan(edge, partial)
        let reopening = try XCTUnwrap(CreditDrawer.Travel(from: edge, to: 120, now: again, reduced: false))
        XCTAssertEqual(reopening.height(at: again), edge)
        XCTAssertEqual(reopening.height(at: again.addingTimeInterval(reopening.duration + 0.01)), 120)
        XCTAssertNil(CreditDrawer.Travel(from: nil, to: 120, now: now, reduced: false))
        XCTAssertNil(CreditDrawer.Travel(from: 120, to: 120, now: now, reduced: false))
        XCTAssertEqual(closing.height(at: turn.addingTimeInterval(closing.duration + 0.01)), 0)
        XCTAssertEqual(opening.height(at: now.addingTimeInterval(opening.duration + 0.01)), 120)
        // A marker 30 points from the top travels only the short distance
        // out of the seam. Scaling the whole poster would move it to 15.
        func render(_ amount: CGFloat) throws -> CGImage {
            let view = Color.white.frame(width: 90, height: 120)
                .overlay(alignment: .top) { Color.black.frame(height: 8).offset(y: 30) }
                .modifier(CreditDrawer(height: 120 * amount, lift: 12 * (1 - amount)))
                .frame(width: 90, height: 120, alignment: .top)
                .background(Color.black)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 1
            return try XCTUnwrap(renderer.cgImage)
        }
        func light(_ image: CGImage, at y: Int) throws -> Bool {
            try gray(image, at: y) > 128
        }
        let half = try render(0.5)
        XCTAssertEqual(half.height, 120)
        XCTAssertTrue(try light(half, at: 16))
        XCTAssertFalse(try light(half, at: 27))
        XCTAssertTrue(try light(half, at: 52))
        XCTAssertFalse(try light(half, at: 70))
        XCTAssertFalse(try light(render(0), at: 4))
        XCTAssertTrue(try light(render(1), at: 114))
    }

    private let pagePath = "api/v1/discovery/connections"
    private let followPath = "api/v1/discovery/interests"

    private var grantJSON: String {
        """
        {"account_id":"\(CorpusSession.account)","server_id":"\(CorpusSession.server)","policy_revision":7,"corpus_revision":11}
        """
    }

    private func creditBatch(_ numbers: [Int], next: String = "") -> NativeResponse {
        let films = numbers.map { number in
            """
            {"title":"Film \(number)","subtitle":"Film · 2024 · 90 min","reasons":["Editor"],"actions":[],
             "open":{"media_id":{"Movie":"\(LibraryFixtures.id(number))"},"library_id":"\(CorpusSession.movies)"}}
            """
        }.joined(separator: ",")
        let actions = next.isEmpty ? "" : """
        {"label":"More","request":{"source":{"person":15},"view":"explore","page":1,\(next)}}
        """
        return NativeResponse(status: 200, body: Data("""
        {"status":"success","data":{"title":"Ari Shore","detail":"","actions":[],
         "groups":[{"kind":"credits","title":"In your library","detail":"","items":[\(films)],"actions":[\(actions)]}],
         "coverage":{"movies":23,"movies_with_credits":23,"episodes":0,"episodes_with_credits":0,
         "episodes_with_guests":0,"series":0,"series_with_credits":0},"authority":\(grantJSON)}}
        """.utf8))
    }

    @MainActor
    func testSeeAllStartsWithTheDrawerAndReturnsToALaterTitle() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.features = fixture.data.features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        let crew = DetailRail(kind: .crew, title: "Crew", card: .profile, state: .available,
                              items: [DetailRailItem(id: "editor", title: "Ari Shore", personID: 15)])
        XCTAssertTrue(shell.open(.detail(item: item)))
        func visit() throws -> DetailCreditSource {
            try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: [crew]))
        }
        try visit().choose(15, in: .crew, portrait: "editor")
        let credit = try visit()
        let credits = DetailCredits()
        let first = creditBatch(Array(0x101...0x110), next: #""filters":{"hide_watched":false}"#)
        let second = creditBatch([0x101, 0x110, 0x111, 0x112], next: #""topic":"unrelated""#)
        fixture.json.answer(pagePath, first, NativeResponse(status: 503, body: Data()), second)
        await credits.read(credit)
        guard case .matches(let row) = credits.visible(credit) else { return XCTFail("Missing credits") }
        XCTAssertEqual(row.films.count, 8)
        let count = fixture.json.requests.count
        credits.showAll(credit)
        let grid = try XCTUnwrap(credits.grid)
        XCTAssertEqual(grid.films.count, 15)
        XCTAssertEqual(grid.next, 1)
        XCTAssertEqual(fixture.json.requests.count, count)
        await grid.more()
        XCTAssertTrue(grid.failed)
        XCTAssertEqual(grid.films.count, 15)
        await grid.more()
        XCTAssertNil(grid.next)
        XCTAssertFalse(grid.failed)
        XCTAssertEqual(grid.films.count, 17)
        guard case .json(let data) = fixture.json.requests.last?.body,
              let body = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return XCTFail("Missing continuation")
        }
        XCTAssertEqual((body["source"] as? [String: Int])?["person"], 15)
        XCTAssertEqual(body["page"] as? Int, 1)
        let last = try XCTUnwrap(grid.films.last)
        XCTAssertEqual(last.credit, "Editor")
        grid.open(last)
        XCTAssertFalse(credit.current)
        XCTAssertFalse(grid.current)
        shell.back(.system)
        let back = try visit()
        XCTAssertEqual(back.section, .crew)
        XCTAssertEqual(back.gridReturn?.route, last.route)
        XCTAssertEqual(back.gridReturn?.page, 1)
        fixture.json.answer(pagePath, first, second)
        await credits.read(back)
        let returned = try XCTUnwrap(credits.grid)
        back.restored()
        let route = await returned.restore()
        XCTAssertEqual(route, last.route)
        XCTAssertNil(try visit().gridReturn)
        credits.dismiss(grid)
        XCTAssertTrue(returned.current)
        credits.dismiss(returned)
        returned.open(last)
        XCTAssertTrue(back.current)
        XCTAssertNil(credits.grid)

        // A slow page can't reopen the old grid or supply posters to a new visit.
        let here = try visit()
        credits.showAll(here)
        let pending = try XCTUnwrap(credits.grid)
        fixture.json.held = [pagePath]
        fixture.json.answer(pagePath, second)
        let loading = Task { await pending.more() }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        credits.dismiss(pending)
        credits.showAll(here)
        let fresh = try XCTUnwrap(credits.grid)
        fixture.json.release()
        let accepted = await loading.value
        XCTAssertFalse(accepted)
        XCTAssertTrue(fresh.current)
        XCTAssertEqual(fresh.films.count, 15)
        XCTAssertEqual(fresh.next, 1)
        fixture.data.follow(.ready(CorpusSession.identity(policy: 9)))
        XCTAssertFalse(fresh.current)
        let requests = fixture.json.requests.count
        await fresh.more()
        XCTAssertEqual(fixture.json.requests.count, requests)
    }

    @MainActor
    func testSeeAllRequiresRealOverflowOrAContinuationForThisCredit() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let origin = MediaConnections.Node(work: ["Movie": try XCTUnwrap(BrowseID(LibraryFixtures.id(0x101)))])
        let eight = Array(0x101...0x109) + [0x102]
        fixture.json.answer(pagePath, creditBatch(eight, next: #""topic":"another choice""#),
                            creditBatch(eight, next: #""filters":{"first_role":"Director"}"#),
                            creditBatch(eight, next: #""text":"""#), creditBatch(eight + [0x10A]))
        for (index, expected) in [false, false, true, true].enumerated() {
            let reply = try await features.connections(.init(source: .init(person: 15)), in: session)
            let row = try XCTUnwrap(DetailMatches(reply, for: origin, person: 15))
            XCTAssertEqual(row.films.count, 8)
            XCTAssertEqual(row.all != nil, expected, "response \(index)")
            XCTAssertNil(DetailMatches(reply, for: origin, person: nil)?.all)
        }
    }

    private func detailAnswer() -> NativeResponse {
        let original = LibraryFixtures.id(0x101)
        let match = LibraryFixtures.id(0x102)
        let library = CorpusSession.movies
        let film = """
        {"title":"The Evening","subtitle":"Film · 2025 · 91 min","reasons":["Editor"],"actions":[],
         "open":{"media_id":{"Movie":"\(match)"},"library_id":"\(library)"}}
        """
        return NativeResponse(status: 200, body: Data("""
        {"status":"success","data":{"title":"Ari Shore","detail":"","actions":[],
         "groups":[{"kind":"similarity","title":"Borders","detail":"Shared subject","items":[\(film)],"actions":[]},
             {"kind":"credits","title":"Ari Shore · Director","detail":"Shared credit","items":[
                {"title":"Here","subtitle":"","reasons":[],"actions":[],
                 "open":{"media_id":{"Movie":"\(original)"},"library_id":"\(library)"}},
                {"title":"No route","subtitle":"","reasons":[],"actions":[]},\(film),\(film)],"actions":[]}],
         "coverage":{"movies":3,"movies_with_credits":3,"episodes":0,"episodes_with_credits":0,
             "episodes_with_guests":0,"series":0,"series_with_credits":0},"authority":\(grantJSON)}}
        """.utf8))
    }

    private func relatedAnswer(library: String = CorpusSession.movies) -> NativeResponse {
        let original = LibraryFixtures.id(0x101)
        func film(_ n: Int, _ label: String, _ reason: String = "") -> String {
            """
            {"title":"\(label)","subtitle":"Film · 1997 · 149 min",
             "open":{"media_id":{"Movie":"\(LibraryFixtures.id(n))"},"library_id":"\(library)"}\(reason)}
            """
        }
        let topic = """
        ,"reason":{"label":"First contact","request":{"source":{"work":{"Movie":"\(original)"}},"topic":"keyword:first contact"}}
        """
        let misdirected = """
        ,"reason":{"label":"Wrong title","request":{"source":{"person":77},"topic":"keyword:first contact"}}
        """
        let group = """
        {"kind":"credits","title":"Ari Shore · Director","detail":"Shared credit",
          "items":[{"title":"The Evening","subtitle":"Film · 2025","reasons":[],"actions":[],
          "open":{"media_id":{"Movie":"\(LibraryFixtures.id(0x102))"},"library_id":"\(library)"}}],"actions":[]}
        """
        return NativeResponse(status: 200, body: Data("""
        {"status":"success","data":{"title":"Arrival","detail":"","actions":[],"groups":[\(group)],
          "related":[\(film(0x101, "Origin")),\(film(0x102, "Featured")),
                     \(film(0x103,"Contact",topic)),\(film(0x103,"Repeated")),
                     \(film(0x105,"Incorrect link",misdirected)),\(film(0x104,"A library title"))],
          "coverage":{"movies":4,"movies_with_credits":2,"episodes":0,"episodes_with_credits":0,
          "episodes_with_guests":0,"series":0,"series_with_credits":0},"authority":\(grantJSON)}}
        """.utf8))
    }

    @MainActor
    func testOneTitleReadAndIndependentPersonPreserveTheRelatedDestination() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let features = fixture.data.features
        store.features = features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertTrue(shell.open(.detail(item: item)))
        let cast = DetailRail(kind: .cast, title: "Cast", card: .profile, state: .available, items: [
            DetailRailItem(id: "actor", title: "Ari Shore", personID: 21)])
        func visit() throws -> DetailCreditSource {
            try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: [cast]))
        }
        let source = try visit()
        let state = DetailCredits()
        fixture.json.answer(pagePath, relatedAnswer(), detailAnswer())
        await state.readTitle(source)
        let row = state.related(source)
        XCTAssertEqual(fixture.json.count(pagePath), 1)
        XCTAssertEqual(fixture.json.requests.last?.query, [NativeRequest.QueryItem("related", "true")])
        XCTAssertEqual(row.map(\.film.title), ["Contact", "A library title"])
        let card = try XCTUnwrap(row.first)
        XCTAssertNil(row.last?.reason)
        let reason = try XCTUnwrap(card.reason)
        let target = try XCTUnwrap(state.relatedPoster(card, for: source))
        source.follow(reason, for: card.film, using: target)
        let path = try XCTUnwrap(features.connectionTrails[source.frame])
        XCTAssertEqual(path.query, reason.request)
        XCTAssertFalse(path.back())
        XCTAssertEqual(fixture.json.count(followPath), 0)
        features.connectionTrails.remove(source.frame)
        source.choose(21, in: .cast, portrait: "actor")
        let selected = try visit()
        XCTAssertEqual(source.titleKey, selected.titleKey)
        XCTAssertFalse(target.posterIsCurrent(card.id.item))
        await state.read(selected)
        XCTAssertEqual(fixture.json.requests.last?.query, [])
        XCTAssertEqual(state.related(selected).map(\.id), row.map(\.id))
        let current = try XCTUnwrap(state.relatedPoster(card, for: selected))
        selected.open(card.film, using: current, related: .init(target: card.id, first: card.id))
        XCTAssertEqual(ShellRoute(shell.view), .detail(card.id.item))
        shell.back(.system)
        let back = try visit()
        XCTAssertNil(back.reveal)
        XCTAssertEqual(back.relatedReturn?.target, card.id)
        XCTAssertNotEqual(back.titleKey, selected.titleKey)
        XCTAssertFalse(current.posterIsCurrent(card.id.item))
        XCTAssertEqual(back.selectedItem, "actor")
        XCTAssertTrue(state.related(back).isEmpty)
        fixture.json.answer(pagePath, detailAnswer())
        await state.readTitle(back)
        XCTAssertTrue(state.related(back).isEmpty)
        XCTAssertFalse(current.posterIsCurrent(card.id.item))
        back.restored()
        XCTAssertNil(try visit().relatedReturn)
        XCTAssertEqual(try visit().selectedItem, "actor")
    }

    @MainActor
    func testALateTitleMatchesTheVisitWithoutReplacingThePerson() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.features = fixture.data.features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertTrue(shell.open(.detail(item: item)))
        let cast = DetailRail(kind: .cast, title: "Cast", card: .profile, state: .available, items: [
            DetailRailItem(id: "actor", title: "Ari Shore", personID: 21)])
        func visit() throws -> DetailCreditSource {
            try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: [cast]))
        }
        let state = DetailCredits()
        let opening = try visit()
        fixture.json.held = [pagePath]
        fixture.json.answer(pagePath, detailAnswer(), relatedAnswer())
        let loading = Task { await state.readTitle(opening) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        opening.choose(21, in: .cast, portrait: "actor")
        let actor = try visit()
        await state.read(actor)
        fixture.json.release()
        await loading.value
        guard case .matches(let matches) = state.visible(actor) else { return XCTFail("Person lost") }
        XCTAssertEqual(matches.title, "Ari Shore")
        XCTAssertEqual(state.related(actor).map(\.film.title), ["Contact", "A library title"])
        actor.choose(nil)
        let cleared = try visit()
        XCTAssertEqual(state.related(cleared).count, 2)
        XCTAssertEqual(fixture.json.count(pagePath), 2)
        XCTAssertEqual(fixture.json.requests.filter { $0.query == [.init("related", "true")] }.count, 1)
    }

    @MainActor
    func testRelatedCardsFitAndCannotSurviveAChangedGrant() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.features = fixture.data.features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertTrue(shell.open(.detail(item: item)))
        let source = try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: []))
        let state = DetailCredits()
        fixture.json.answer(pagePath, relatedAnswer(library: LibraryFixtures.id(0x998)), relatedAnswer())
        await state.readTitle(source)
        XCTAssertTrue(state.related(source).isEmpty)
        await state.readTitle(source)
        let row = state.related(source)
        let film = try XCTUnwrap(row.first)
        let target = try XCTUnwrap(state.relatedPoster(film, for: source))
        for (type, size, cards) in [(DynamicTypeSize.large, CGSize(width: 320, height: 600), row),
                                     (.accessibility2, CGSize(width: 320, height: 600), row),
                                     (.large, CGSize(width: 720, height: 312), row),
                                     (.large, CGSize(width: 720, height: 312), [film])] {
            let view = ScrollViewReader { proxy in
                DetailRelatedRow(source: source, credits: state, items: cards, images: store.images,
                                 page: proxy, viewport: size)
                    .environment(\.dynamicTypeSize, type)
                    .padding(.horizontal, 16)
            }
            let rendered = await hostedImage(view, width: size.width)
            XCTAssertLessThanOrEqual(rendered.size.width, size.width + 1)
            XCTAssertGreaterThan(rendered.size.height, 100)
        }
        fixture.data.follow(.ready(CorpusSession.identity(policy: 9)))
        XCTAssertTrue(state.related(source).isEmpty)
        XCTAssertFalse(target.posterIsCurrent(film.id.item))
    }

    @MainActor
    func testAboutIsExplicitEvenWhenThereAreNoOtherTitles() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.features = fixture.data.features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertTrue(shell.open(.detail(item: item)))
        let credit = DetailRailItem(id: "voice", title: "Ari Shore", subtitle: "Narrator", personID: 42)
        let cast = DetailRail(kind: .cast, title: "Cast", card: .profile, state: .available, items: [
            credit, DetailRailItem(id: "other", title: "Ari Shore", personID: 17)])
        func visit() throws -> DetailCreditSource {
            try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: [cast]))
        }
        func answer(_ fields: String) -> NativeResponse {
            NativeResponse(status: 200, body: Data("""
            {"status":"success","data":{"title":"Ari Shore","detail":"","actions":[],
              "profile":{"title_count":1,\(fields)},
              "groups":[{"kind":"credits","title":"","detail":"","items":[
                  {"title":"Here","subtitle":"","reasons":[],"actions":[],
                   "open":{"media_id":{"Movie":"\(item.media)"},"library_id":"\(CorpusSession.movies)"}}
              ],"actions":[]}],
              "coverage":{"movies":1,"movies_with_credits":1,"episodes":0,"episodes_with_credits":0,
                  "episodes_with_guests":0,"series":0,"series_with_credits":0},"authority":\(grantJSON)}}
            """.utf8))
        }
        let preview = answer(#""id":42,"about":{"source":{"person":42},"view":"profile"}"#)
        let full = answer("""
            "id":42,"department":"Acting","born":"May 2, 1960","died":"April 15, 2008",
            "age":47,"birthplace":"Somewhere, United Kingdom","biography":"Ari was a narrator."
            """)
        let state = DetailCredits()
        try visit().choose(42, in: .cast, portrait: credit.id)
        let source = try visit()
        fixture.json.answer(pagePath, preview, full, answer(#""id":17"#))
        await state.read(source)
        guard case .empty = state.visible(source) else { return XCTFail("Only the starting film should be excluded") }
        let person = try XCTUnwrap(state.profile(source))
        XCTAssertEqual(person.summary, "1 title in your library")
        XCTAssertEqual(source.selectedCredit, credit)
        let button = ConnectionAbout(name: credit.title, profile: person, features: source.entry.features,
                                     session: source.entry.session, current: { source.current }, credit: credit)
        let compact = await hostedImage(button.environment(\.dynamicTypeSize, .accessibility1), width: 288)
        XCTAssertLessThanOrEqual(compact.size.width, 289)
        XCTAssertEqual(fixture.json.requests.count, 1)
        let query = try XCTUnwrap(person.about)
        let page = try await source.entry.features.connections(query, in: source.entry.session)
        XCTAssertEqual(fixture.json.requests.count, 2)
        let details = try XCTUnwrap(page.profile)
        XCTAssertEqual(details.summary, "Died aged 47 · Somewhere, United Kingdom")
        XCTAssertEqual(details.biography, "Ari was a narrator.")
        XCTAssertNil(details.about)
        XCTAssertEqual(page.profileTitles, ["Here"])
        let body = ConnectionProfileContent(name: credit.title, profile: details, titles: page.profileTitles,
                                            credit: credit, work: "Here")
        let rendered = await hostedImage(body.environment(\.dynamicTypeSize, .accessibility2), width: 288)
        XCTAssertLessThanOrEqual(rendered.size.width, 289)
        XCTAssertGreaterThan(rendered.size.height, 400)
        do {
            _ = try await source.entry.features.connections(query, in: source.entry.session)
            XCTFail("A namesake must not supply another person's biography")
        } catch ResponseError.Malformed {}
        source.choose(17, in: .cast)
        XCTAssertNil(state.profile(source))
        XCTAssertNil(state.profile(try visit()))
    }

    func testOnlyAPersonsOwnCreditCanDescribeTheFilm() {
        var card = MediaConnections.Card(title: "The Evening", subtitle: "", reasons: ["Editor"], open: nil, actions: [])
        XCTAssertEqual(card.detailRole(for: "Ari Shore", hasSharedFacts: false), "Editor")
        XCTAssertNil(card.detailRole(for: "Ari Shore", hasSharedFacts: true))
        let role = MediaConnections.Fact(label: "Cast", value: "Ari Shore")
        card.evidence = [.init(scope: "With another film", facts: [role])]
        XCTAssertNil(card.detailRole(for: "Ari Shore", hasSharedFacts: false))
        card.evidence = [.init(scope: "", facts: [.init(label: "Director", value: "Jo Bell"), role])]
        XCTAssertEqual(card.detailRole(for: "Ari Shore", hasSharedFacts: false), "Cast")
        XCTAssertNil(card.detailRole(for: "Elsewhere", hasSharedFacts: false))
    }

    @MainActor
    func testFilmSuggestionsFollowTheSelectedCreditBelowItsOwnRow() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.features = fixture.data.features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertTrue(shell.open(.detail(item: item)))
        let cast = DetailRail(kind: .cast, title: "Cast", card: .profile, state: .available, items: [
            DetailRailItem(id: "other", title: "Ari Shore", personID: 41),
            DetailRailItem(id: "actor", title: "Ari Shore", personID: 42)])
        let crew = DetailRail(kind: .crew, title: "Crew", card: .profile, state: .available, items: [
            DetailRailItem(id: "director", title: "Ari Shore", personID: 42),
            DetailRailItem(id: "editor", title: "Ari Shore", personID: 42)])
        func visit(_ rails: [DetailRail]) throws -> DetailCreditSource {
            try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: rails))
        }
        let initial = try visit([cast, crew])
        XCTAssertNil(initial.section)
        XCTAssertNil(initial.selectedItem)
        initial.choose(42, in: .cast)
        let actor = try visit([cast, crew])
        XCTAssertEqual(actor.section, .cast)
        XCTAssertEqual(actor.selectedItem, "actor")
        actor.choose(42, in: .crew, portrait: "editor")
        let editor = try visit([cast, crew])
        XCTAssertFalse(actor.current)
        XCTAssertEqual(editor.section, .crew)
        XCTAssertEqual(editor.selectedItem, "editor")
        let credits = DetailCredits()
        fixture.json.answer(pagePath, detailAnswer())
        await credits.read(editor)
        guard case .matches(let row) = credits.visible(editor) else { return XCTFail("No credits") }
        let film = try XCTUnwrap(row.films.first)
        let target = try XCTUnwrap(credits.poster(film, for: editor))
        let attached = ScrollViewReader { proxy in
            VStack(alignment: .leading, spacing: 0) {
                DetailRailView(rail: crew, images: nil, canLaunch: true, open: { _ in }, play: { _ in },
                               creditSource: editor, attached: true)
                CreditSlot(face: CreditFace(editor, .matches(row), credits), gap: DetailRailView.creditGap) { face, settled in
                    DetailCreditRow(face: face, images: store.images, page: proxy,
                                    viewport: CGSize(width: 390, height: 844), settled: settled)
                }
            }
            .padding(.horizontal, 16)
            .environment(\.dynamicTypeSize, .large)
        }
        let view = await hostedImage(attached, width: 390)
        XCTAssertLessThanOrEqual(view.size.width, 391)
        XCTAssertGreaterThan(view.size.height, 260)
        XCTAssertLessThan(view.size.height, 520, "A horizontal rail must fit its credits in a tall page")
        editor.open(film, using: target)
        shell.back(.system)
        let restored = try visit([cast, crew])
        XCTAssertEqual(restored.section, .crew)
        XCTAssertEqual(restored.selectedItem, "editor")
        XCTAssertEqual(restored.reveal, film.route)
        restored.restored()
        XCTAssertEqual(try visit([cast, crew]).section, .crew)
        try visit([cast, crew]).choose(nil)
        XCTAssertFalse(restored.current)
        XCTAssertNil(try visit([cast, crew]).section)
        XCTAssertNil(try visit([crew]).section)
        XCTAssertNil(try visit([]).section)
    }

    @MainActor
    func testInlineCreditsKeepTheLinkAndRestoreOnlyThePosition() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let features = fixture.data.features
        store.features = features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        let rails = [DetailRail(kind: .cast, title: "Cast", card: .profile, state: .available, items: [
            DetailRailItem(id: "one", title: "Ari Shore", personID: 14),
            DetailRailItem(id: "two", title: "Ari Shore", personID: 15)])]
        XCTAssertTrue(shell.open(.detail(item: item)))
        func visit() throws -> DetailCreditSource {
            try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: rails))
        }
        let first = try visit()
        let credits = DetailCredits()
        XCTAssertNil(credits.visible(first))
        fixture.json.answer(pagePath, detailAnswer())
        await credits.read(first)
        guard case .matches(let row) = credits.visible(first) else { return XCTFail("Missing credit") }
        XCTAssertEqual(row.lead, "Also directed by")
        XCTAssertEqual(row.title, "Ari Shore")
        XCTAssertEqual(row.films.count, 1)
        let pick = try XCTUnwrap(row.films.first)
        XCTAssertEqual(pick.subtitle, "2025 · 91 min")
        XCTAssertNil(pick.credit)
        XCTAssertFalse(first.entry.permitsPoster(pick.route.item))
        let poster = try XCTUnwrap(credits.poster(pick, for: first))
        XCTAssertTrue(poster.posterIsCurrent(pick.route.item))
        first.choose(15)
        let credit = try visit()
        XCTAssertNil(credits.visible(first))
        poster.open(pick.route)
        XCTAssertNil(features.connectionTrails[first.frame])
        guard case .loading = credits.visible(credit) else { return XCTFail("No progress") }
        fixture.json.answer(pagePath, detailAnswer())
        await credits.read(credit)
        guard case .json(let bytes) = fixture.json.requests.last?.body,
              let body = try JSONSerialization.jsonObject(with: bytes) as? [String: Any] else {
            return XCTFail("Missing request")
        }
        XCTAssertEqual((body["source"] as? [String: Int])?["person"], 15)
        guard case .matches(let work) = credits.visible(credit) else { return XCTFail("Missing matches") }
        XCTAssertEqual(work.lead, "More credits for")
        XCTAssertEqual(work.films.map(\.credit), ["Editor"])
        let film = try XCTUnwrap(work.films.first)
        let target = try XCTUnwrap(credits.poster(film, for: credit))
        for (type, size) in [(DynamicTypeSize.large, CGSize(width: 320, height: 600)),
                             (.accessibility2, CGSize(width: 320, height: 600)),
                             (.large, CGSize(width: 720, height: 312))] {
            let view = ScrollViewReader { proxy in
                DetailCreditRow(face: CreditFace(credit, .matches(work), credits),
                                images: store.images, page: proxy, viewport: size)
                    .environment(\.dynamicTypeSize, type)
                    .padding(.horizontal, 16)
            }
            let rendered = await hostedImage(view, width: size.width)
            XCTAssertLessThanOrEqual(rendered.size.width, size.width + 1)
        }
        credit.open(film, using: target)
        XCTAssertFalse(credit.current)
        XCTAssertNil(features.detailChoices[shell.view.top.id])
        shell.back(.system)
        let back = try visit()
        XCTAssertEqual(back.key.person, 15)
        XCTAssertEqual(back.reveal, film.route)
        back.restored()
        XCTAssertNil(try visit().reveal)
        fixture.data.follow(.ready(CorpusSession.identity(policy: 9)))
        XCTAssertNil(features.detailChoices[first.frame])
        XCTAssertNil(credits.visible(back))
        target.open(film.route)
        XCTAssertNil(features.connectionTrails[first.frame])
    }

    @MainActor
    func testSelectingAnotherPersonDropsTheLateReplyAndRetryIsExplicit() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.features = fixture.data.features
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        let cast = DetailRail(kind: .cast, title: "Cast", card: .profile, state: .available, items: [
            DetailRailItem(id: "a", title: "Ari", personID: 1),
            DetailRailItem(id: "b", title: "Lee", personID: 2)])
        XCTAssertTrue(shell.open(.detail(item: item)))
        func visit() throws -> DetailCreditSource {
            try XCTUnwrap(DetailCreditSource(shell, store, item: item, rails: [cast]))
        }
        let state = DetailCredits()
        try visit().choose(1)
        let old = try visit()
        fixture.json.answer(pagePath, detailAnswer())
        fixture.json.held = [pagePath]
        let read = Task { await state.read(old) }
        await fixture.json.waitForHeldRequest()
        old.choose(2)
        let new = try visit()
        fixture.json.held = []
        fixture.json.release()
        await read.value
        XCTAssertNil(state.visible(old))
        guard case .loading = state.visible(new) else { return XCTFail("Old response was accepted") }
        fixture.json.answer(pagePath, NativeResponse(status: 503, body: Data()), answer())
        await state.read(new)
        guard case .failed = state.visible(new) else { return XCTFail("No retry") }
        new.choose(new.key.person)
        let retry = try visit()
        XCTAssertNotEqual(new.key, retry.key)
        await state.read(retry)
        guard case .empty = state.visible(retry) else { return XCTFail("Unexpected unrelated group") }
        retry.choose(nil)
        let automatic = try visit()
        fixture.json.answer(pagePath, NativeResponse(status: 404, body: Data()))
        await state.read(automatic)
        XCTAssertNil(state.visible(automatic))
    }

    private func answer(library: String = CorpusSession.shows) -> NativeResponse {
        NativeResponse(status: 200, body: Data("""
        {"status":"success",
        "data":{"title":"Two collaborators","detail":"Shared work",
            "actions":[{"label":"Choose","request":{"source":{"person":42},"view":"choose","filters":{"first_role":"Director"},"omit":[{"work":{"Movie":"00000000-0000-4000-8000-000000000008"}}],"page":2}}],
            "groups":[{"kind":"shared","title":"Episodes","detail":"Credited together",
                "items":[{"title":"The Return","subtitle":"S2 E1","reasons":["Director and guest"],
                "open":{"media_id":{"Episode":"\(LibraryFixtures.id(0x401))"},"library_id":"\(library)","series_id":"\(LibraryFixtures.id(0x201))","season_id":"\(LibraryFixtures.id(0x301))","poster_iid":null},"actions":[]}],"actions":[],"interest":null}],"notice":null,"search_hint":null,
            "coverage":{"movies":20,"movies_with_credits":15,"episodes":10,"episodes_with_credits":10,"episodes_with_guests":5,"series":1,"series_with_credits":1},"authority":\(grantJSON)}}
        """.utf8))
    }

    @MainActor
    func testSharedEpisodeAndSearchKeepTypedRolesAndOmissions() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(pagePath, answer())
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let item = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        let origin = try XCTUnwrap(MediaConnections.Node.origin(.detail(item)))
        let trail = MediaConnections.Trail(origin: origin)
        let page = try await features.connections(trail.query, in: session)
        let episode = try XCTUnwrap(page.groups.first?.items.first?.open?.route)
        XCTAssertEqual(episode.kind, .episode)
        XCTAssertEqual(episode.media.value, LibraryFixtures.id(0x401))
        XCTAssertEqual(episode.series?.value, LibraryFixtures.id(0x201))
        XCTAssertEqual(episode.library.value, CorpusSession.shows)
        let choice = try XCTUnwrap(page.actions.first?.request)
        trail.read(choice)
        let next = choice.searching("  Éva  ")
        trail.read(next)
        _ = try await features.connections(next, in: session)
        guard case .json(let bytes) = fixture.json.requests.last?.body,
              let body = try JSONSerialization.jsonObject(with: bytes) as? [String: Any] else {
            return XCTFail("Missing Connections request")
        }
        XCTAssertEqual((body["expected"] as? [String: Any])?["account_id"] as? String, CorpusSession.account)
        XCTAssertEqual(body["text"] as? String, "Éva")
        XCTAssertEqual(body["page"] as? Int, 0)
        XCTAssertEqual((body["filters"] as? [String: Any])?["first_role"] as? String, "Director")
        let omit = try XCTUnwrap(body["omit"] as? [[String: [String: String]]])
        XCTAssertEqual(omit.first?["work"]?["Movie"], "00000000-0000-4000-8000-000000000008")
        XCTAssertTrue(trail.back())
        XCTAssertEqual(trail.query, choice)
        XCTAssertTrue(trail.back())
        XCTAssertEqual(trail.query.source, origin)
        XCTAssertFalse(trail.back())
        XCTAssertTrue(fixture.json.requests.allSatisfy(\.replayAfterRefresh))
        fixture.json.answer(followPath, NativeResponse(status: 200, body: Data("""
        {"status":"success","data":{"topic":"cast:9","follow":true,"expected":\(grantJSON)}}
        """.utf8)))
        try await features.connectionInterest(.init(topic: "cast:9", follow: true, expected: page.authority), in: session)
        XCTAssertEqual(fixture.json.paths(), [pagePath, pagePath, followPath])
        XCTAssertEqual(fixture.json.requests.last?.replayAfterRefresh, false)
    }

    @MainActor
    func testForbiddenLibrariesAndLateRepliesFailClosed() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let session = try XCTUnwrap(features.session)
        let query = MediaConnections.Query(source: .init(person: 42))
        fixture.json.answer(pagePath, answer(library: LibraryFixtures.id(0x999)), answer())
        do {
            _ = try await features.connections(query, in: session)
            XCTFail("An ungranted library must invalidate the whole result")
        } catch {}
        fixture.json.held = [pagePath]
        let delayed = Task { try await features.connections(query, in: session) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.follow(.ready(CorpusSession.identity(policy: 8, permitted: [CorpusSession.movies])))
        fixture.json.release()
        do {
            _ = try await delayed.value
            XCTFail("The old access grant must not outlive the request")
        } catch NativeRequestError.stale {}
    }
}
