import Foundation
import XCTest
import SwiftUI
import UIKit
import FerrexFoundation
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
    func testTitleControlFitsAlongsideBackAndSelectionBelongsToItsFrame() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let features = fixture.data.features
        store.features = features
        let title = ItemKey(kind: .movie, media: LibraryFixtures.id(0x101), series: nil, library: CorpusSession.movies)
        XCTAssertTrue(shell.open(.detail(item: title)))
        let caller = shell.view.caller
        let host = UIHostingController(rootView: MediaConnectionsButton(route: .detail(title))
            .environment(store).environment(shell).environment(\.dynamicTypeSize, .accessibility3))
        let size = host.sizeThatFits(in: CGSize(width: 156, height: 100))
        XCTAssertGreaterThanOrEqual(size.height, 44)
        XCTAssertGreaterThanOrEqual(size.width, 44)
        XCTAssertLessThanOrEqual(size.width, 156)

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

    private let pagePath = "api/v1/discovery/connections"
    private let followPath = "api/v1/discovery/interests"

    private var grantJSON: String {
        """
        {"account_id":"\(CorpusSession.account)","server_id":"\(CorpusSession.server)","policy_revision":7,"corpus_revision":11}
        """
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
