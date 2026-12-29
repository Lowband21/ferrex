import SwiftUI
import UIKit
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient
@testable import FerrexDesign

/// The composed app in one look and in another, as it stands on a screen.
final class LookPagesTests: XCTestCase {
    @MainActor
    func testTheKeptLookIsThereBeforeTheFirstFrame() async throws {
        let files = LookSample.files()
        let folder = LookFiles.folder(server: DevelopmentLibrary.server, account: "alice")
        files.add(LookSample.picture(), as: LookSample.first, in: folder)
        files.keep(Look(colors: ["color.browse.canvas": FerrexARGB(0xFF40_1020)], picture: LookSample.first), in: folder)
        files.remember(last: folder)
        let phone = LookPhone(looks: files)
        defer { phone.close() }
        XCTAssertEqual(FerrexLook.current.palette[.canvas], FerrexARGB(0xFF40_1020))
        phone.show()
        func share() -> Double { phone.screen.pixels().share(like: phone.screen.ground()) }
        XCTAssertGreaterThan(share(), 0.6)

        try await phone.signIn()
        await phone.screen.settle()
        XCTAssertGreaterThan(share(), 0.3)
        await phone.app.session.signOut()
        await phone.screen.settle()
        XCTAssertGreaterThan(share(), 0.6, "It stays after signing out")
    }

    @MainActor
    func testTheAppAsksOnceItIsReadyAndWheneverItComesBack() async throws {
        let runtime = FakeSessionRuntime(state: .signedOut(server: SessionFixtures.server, reason: .noSession))
        runtime.response = LookSample.answer(##"{"colors":{"color.accent":"#B9A7E8FF"}}"##)
        let phone = LookPhone(looks: LookSample.files(), runtime: runtime)
        defer { phone.close() }
        phone.show()
        await phone.screen.settle()
        let question = FakeSessionRuntime.Call.send("api/v1/users/me/look")
        func asked() -> Int { runtime.calls.filter { $0 == question }.count }
        XCTAssertEqual(asked(), 0, "Nobody is signed in")
        runtime.publish(.ready(SessionFixtures.identity()))
        await phone.screen.settle()
        XCTAssertEqual(asked(), 1)
        XCTAssertEqual(FerrexLook.current.palette[.accent], FerrexARGB(0xFFB9_A7E8))
        runtime.publish(.ready(SessionFixtures.identity(epoch: 2)))
        // The Control Center comes and goes, then the app leaves.
        for phase in [ScenePhase.inactive, .active, .inactive, .background] {
            phone.front.phase = phase
            await phone.screen.settle()
        }
        XCTAssertEqual(asked(), 1)
        phone.front.phase = .active
        await phone.screen.settle()
        XCTAssertEqual(asked(), 2)
    }

    @MainActor
    func testEveryPageFollowsTheLookAndComesBack() async throws {
        let phone = LookPhone()
        defer { phone.close() }
        try await follow(LookPhone.Page.development, on: phone)
    }

    @MainActor
    func testEveryPageOfAServerFollowsTheLookAndComesBack() async throws {
        let phone = try LookPhone.recorded()
        defer { phone.close() }
        try await follow(LookPhone.Page.recorded, on: phone)

        // The list that a page came from follows too, though nobody sees it meanwhile.
        let page = await phone.screen.still()
        phone.screen.change(to: LookSample.red, nil)
        await phone.screen.settle()
        phone.app.account.path = []
        await phone.screen.settle()
        let list = await phone.screen.still()
        XCTAssertNil(list.leftovers(of: page))
    }

    /// Changes the look on each page and takes it back.
    @MainActor
    private func follow(_ pages: [LookPhone.Page], on phone: LookPhone) async throws {
        let picture = try LookSample.image(.orange)
        phone.show()
        for page in pages {
            try await phone.open(page)
            phone.screen.window.endEditing(true)
            let before = await phone.screen.still()
            phone.screen.change(to: LookSample.red, picture)
            let red = await phone.screen.still()
            let credit = page == .settings([.appAndConnection, .about])
            XCTAssertNil(red.leftovers(of: before, right: page.marks, metadataCredit: credit), "\(page) keeps a color")
            let share = red.share(like: phone.screen.ground())
            XCTAssertTrue(page.hasPicture ? share > 0.2 : share < 0.02, "\(page) shows \(share) of the picture")
            phone.screen.change(to: .shipped, nil)
            let after = await phone.screen.still()
            XCTAssertNil(after.difference(from: before), "\(page) does not come back")
        }
    }

    /// The cursor beside a library opens for a jump, and closes once nobody holds it.
    @MainActor
    func testTheCursorOfALibraryFollowsTheLook() async throws {
        let cards = (1...72).map { BrowseFixture.card($0, in: BrowseFixture.movies, title: "Title \($0)") }
        let groups = try XCTUnwrap(LibraryGroupIndex(requestID: "library:grid", field: .runtime,
                                                     starts: [(0, "120–134 min"), (34, "90–104 min")], cards: cards))
        let cursor = LibraryCursor()
        // Alone. The grid is drawn again by itself, and would draw the cursor with it.
        let rail = LookScreen(LibraryCursorRail(index: groups, cursor: cursor) { _ in }.background { FerrexGround() })
        await rail.settle()
        let alone = await rail.still()
        XCTAssertGreaterThan(alone.share(of: FerrexPalette.shipped[.accent]), 0, "The cursor is there")
        rail.change(to: LookSample.red, nil)
        let redAlone = await rail.still()
        XCTAssertNil(redAlone.leftovers(of: alone))
        XCTAssertGreaterThan(redAlone.share(of: LookSample.red[.accent]), 0)
        rail.close()

        let grid = LibraryGrid(cards: cards, layout: .posters, images: BrowseFixtureImages(), viewportKey: "library:grid",
                               viewports: BrowseViewportRetention(), groupIndex: groups, cursor: cursor) { _ in }
        let screen = LookScreen(grid.background { FerrexGround() })
        defer { screen.close() }
        await screen.settle()
        let closed = await screen.still()
        cursor.dragging = true
        cursor.choose(1)
        await screen.settle(1)
        let before = await screen.still()
        XCTAssertNotNil(before.difference(from: closed), "The cursor is open")
        screen.change(to: LookSample.red, nil)
        let red = await screen.still()
        XCTAssertNil(red.leftovers(of: before))
    }

    /// It lies over its page for a few seconds.
    @MainActor
    func testAMessageFollowsTheLook() async {
        let message = FerrexFeedback("Couldn’t save the channel", "The server did not answer.", kind: .warningToast,
                                     action: FerrexStatusAction("Try again") {})
        let page = FerrexGround().ferrexFeedback(message).tint(.ferrex(.accent)).foregroundStyle(.ferrex(.text))
        let screen = LookScreen(page)
        defer { screen.close() }
        await screen.settle()
        let before = await screen.still()
        XCTAssertGreaterThan(before.share(of: FerrexPalette.shipped[.drawer]), 0.04, "The message is there")
        screen.change(to: LookSample.red, nil)
        let red = await screen.still()
        XCTAssertGreaterThan(red.share(of: LookSample.red[.drawer]), 0.04)
        XCTAssertNil(red.leftovers(of: before))
    }

    @MainActor
    func testTheLookChangesWithoutLosingThePlace() async throws {
        let phone = LookPhone(height: 560)
        defer { phone.close() }
        phone.show()
        try await phone.open(.top(.search))
        let field = try XCTUnwrap(phone.screen.find(UITextField.self))
        XCTAssertTrue(field.becomeFirstResponder())
        field.insertText("Arr")
        await phone.screen.settle()
        try await change(phone)
        XCTAssertTrue(field.isFirstResponder)
        XCTAssertEqual(phone.screen.find(UITextField.self)?.text, "Arr")
        field.resignFirstResponder()

        try await phone.open(.top(.home))
        let scroll = try XCTUnwrap(phone.screen.scrolls().max { $0.contentSize.height < $1.contentSize.height })
        XCTAssertGreaterThan(scroll.contentSize.height, scroll.bounds.height + 80)
        scroll.contentOffset.y = 77
        phone.app.integrations.panel = .diagnostics(UUID())
        await phone.screen.settle()
        let sheet = try XCTUnwrap(phone.screen.host.presentedViewController)
        try await change(phone)
        XCTAssertTrue(phone.screen.host.presentedViewController === sheet)
        XCTAssertFalse(sheet.isBeingDismissed)
        XCTAssertNotNil(scroll.window)
        XCTAssertEqual(scroll.contentOffset.y, 77)
        phone.app.integrations.panel = nil
        await phone.screen.settle()
        XCTAssertEqual(scroll.contentOffset.y, 77)

        try await phone.open(.settings([.appAndConnection]))
        let list = try XCTUnwrap(phone.screen.find(UICollectionView.self))
        let end = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
        XCTAssertGreaterThan(end, 300)
        for place in [end / 2, end] {
            list.contentOffset.y = place
            await phone.screen.settle()
            func rows() -> [Int] { list.visibleCells.map { Int(($0.frame.minY - list.contentOffset.y).rounded()) }.sorted() }
            let before = rows()
            try await change(phone, meanwhile: { XCTAssertEqual(rows(), before) })
            XCTAssertEqual(rows(), before)
        }
    }

    @MainActor
    private func change(_ phone: LookPhone, meanwhile: () -> Void = {}) async throws {
        let before = phone.screen.pixels()
        phone.screen.change(to: LookSample.red, try LookSample.image(.orange))
        await phone.screen.settle()
        XCTAssertFalse(phone.screen.pixels() == before)
        meanwhile()
        phone.screen.change(to: .shipped, nil)
        await phone.screen.settle()
    }
}
