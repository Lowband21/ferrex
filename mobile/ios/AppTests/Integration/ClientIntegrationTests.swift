import Foundation
import SwiftUI
import UIKit
import XCTest
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// The composed app (`ClientAppModel`) driven end to end on the development
/// composition: the same wiring `FerrexClientRoot` presents, with an
/// in-memory session, the development library and a throwaway shell store.
/// Offline and deterministic: nothing dials, and no Keychain is touched.
final class ClientIntegrationTests: XCTestCase {
    /// Launch signed out, connect, sign in (a refusal first), open Home, a
    /// detail page and Back, then Account, a settings page and VoiceOver's
    /// escape, and sign out from Account: every slice follows the session.
    @MainActor
    func testSignedOutLaunchThroughDetailAndSettingsToSignOut() async throws {
        let (app, cleanup) = try makeApp()
        defer { cleanup() }
        app.start()
        XCTAssertEqual(app.session.route, .connect(cancellable: false))
        XCTAssertEqual(app.session.serverDraft, DevelopmentLibrary.server)
        XCTAssertNil(app.shell.scope, "Nothing is bound before sign-in")

        await app.session.connect()
        XCTAssertEqual(app.session.route, .signIn(server: DevelopmentLibrary.server))
        app.session.usernameDraft = "alice"
        await app.session.signIn(password: DevelopmentSessionRuntime.refusedPassword)
        XCTAssertEqual(app.session.signInProblem, .refused(status: 401))
        XCTAssertNil(app.shell.scope)
        await app.session.signIn(password: "secret")
        XCTAssertEqual(app.session.route, .content)
        let scope = try XCTUnwrap(app.shell.scope, "Sign-in binds the shell")
        XCTAssertEqual(scope.authority.account, "alice")
        XCTAssertEqual(Set(scope.permittedLibraries), Set(DevelopmentLibrary.libraries))
        XCTAssertNotNil(app.shell.envelope, "A fresh envelope is admitted for the account")
        let browse = try XCTUnwrap(app.browse)
        XCTAssertEqual(browse.authority, scope.authority, "Browse binds to the same authority")

        // Home, then a card's detail page through the composed detail services.
        let home = try XCTUnwrap(browse.home)
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.status, .ready)
        let shelf = try XCTUnwrap(home.presentation.rows.first { $0.key == "development_movies" })
        let card = try XCTUnwrap(shelf.cards.first)
        let route = try XCTUnwrap(home.route(row: shelf.key, card: card.key))
        let navigator = PhoneShellBrowseNavigator(shell: app.shell)
        navigator.openDetail(route, title: card.title, caller: navigator.caller, leaving: nil)
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: route.item))
        let detail = try XCTUnwrap(app.detail)
        XCTAssertFalse(ShellHeader.isDrawn(over: app.shell.view, detailDrawsChrome: true), "The page draws its own Back")
        let page = DetailPageModel(item: route.item, services: detail.services)
        await page.load()
        XCTAssertEqual(page.phase, .ready)
        XCTAssertEqual(page.content?.title, card.title)
        XCTAssertEqual(page.backLabel, "Back to Home")
        XCTAssertFalse(page.canLaunch, "No player in this build: Rust's launch gate keeps Play off")
        XCTAssertNotNil(page.launchBlocked, "and says why in its own copy")
        page.back()
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertEqual(app.shell.view.destination, .home)

        // Account: its own stack, popped first by VoiceOver's escape.
        app.shell.select(.account)
        XCTAssertEqual(app.shell.view.destination, .account)
        XCTAssertFalse(ShellHeader.isDrawn(over: app.shell.view), "Settings draws the Account title itself")
        await app.account.bindCurrentAccount()
        XCTAssertTrue(app.account.isSignedIn)
        XCTAssertEqual(app.account.signOutAction?.kind, .signOut)
        app.account.open(.appAndConnection)
        XCTAssertTrue(app.shell.escapeBack())
        XCTAssertTrue(app.account.path.isEmpty, "Escape popped the settings page, not the destination")
        XCTAssertEqual(app.shell.view.destination, .account)

        // Sign out from Account, through the session model.
        app.account.request(.signOut)
        let confirmation = try XCTUnwrap(app.account.confirmation)
        app.account.confirm(confirmation)
        await settle { app.session.state.identity == nil && !app.session.isSigningOut }
        XCTAssertEqual(app.session.route, .signIn(server: DevelopmentLibrary.server))
        XCTAssertNil(app.shell.scope, "Sign-out unbinds the shell")
        XCTAssertNil(app.shell.envelope)
        XCTAssertEqual(app.shell.view.destination, .home)
        XCTAssertEqual(app.shell.view.depth, 1)
        XCTAssertNil(browse.authority)
        XCTAssertEqual(browse.library.phase, .unbound, "Browse forgets the account")
        XCTAssertFalse(app.account.isSignedIn)
    }

    /// SHELL-04 and SHELL-05 across a simulated relaunch: the stack, the
    /// library selection and the envelope come back for the same account
    /// after a fresh process signs in again, through the composition's
    /// restore reader and the file store.
    @MainActor
    func testTheShellRestoresAcrossARelaunch() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let (preferences, suite) = makePreferences()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let route: BrowseDetailRoute
        let viewportKey: String
        do {
            let app = ClientAppModel(composition: .development(
                shellStore: FileShellStateStore(directory: directory), clock: FixedClock(), preferences: preferences))
            app.start()
            try await signIn(app)
            let browse = try XCTUnwrap(app.browse)
            app.shell.select(.libraries)
            await browse.library.loadIfNeeded()
            await browse.library.selectLibrary(DevelopmentCatalog.shows)
            let card = try XCTUnwrap(browse.library.currentPage?.cards.last)
            route = try XCTUnwrap(browse.library.route(forCard: card.key))
            viewportKey = try XCTUnwrap(browse.library.viewportKey)
            browse.viewports.record(BrowseViewport(item: card.key, index: 1), for: viewportKey)
            let navigator = PhoneShellBrowseNavigator(shell: app.shell)
            navigator.openDetail(route, title: card.title, caller: navigator.caller, leaving: browse.anchor(for: .libraries))
            XCTAssertEqual(app.shell.view.depth, 2)
            app.saveState()
        }

        let app = ClientAppModel(composition: .development(
            shellStore: FileShellStateStore(directory: directory), clock: FixedClock(), preferences: preferences))
        app.start()
        XCTAssertEqual(app.shell.view.depth, 1, "Nothing is offered before the account signs in")
        try await signIn(app)
        await app.shell.settle()
        XCTAssertEqual(app.shell.view.restore, .idle)
        XCTAssertEqual(app.shell.view.destination, .libraries)
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: route.item), "The detail page returns")
        let browse = try XCTUnwrap(app.browse)
        XCTAssertEqual(browse.library.tab, .series, "The library selection returns with the envelope")
        XCTAssertNotNil(browse.viewports.viewport(for: viewportKey), "Browse's viewport returns too")
        app.shell.back(.explicit)
        XCTAssertEqual(app.shell.view.top.surface, .root)
        XCTAssertEqual(app.shell.view.destination, .libraries)
    }

    /// The process composition: inert while FerrexApp hosts tests, whatever
    /// the arguments; development only with the argument in a debug build;
    /// live otherwise. The inert app supplies no data, so every data screen
    /// is the explicit unavailable state.
    @MainActor
    func testTheLaunchCompositionIsInertWhileHostingTests() {
        XCTAssertEqual(ClientAppModel.launched.compositionName, "inert")
        XCTAssertEqual(ClientComposition.forLaunch(mode: .hostingTests,
                                                   arguments: ["app", ClientComposition.developmentArgument]).kind, .inert)
        XCTAssertEqual(ClientComposition.forLaunch(mode: .live, arguments: ["app"]).kind, .live)
        #if DEBUG
        XCTAssertEqual(ClientComposition.forLaunch(mode: .live, arguments: ["app", ClientComposition.developmentArgument]).kind,
                       .development)
        #endif
        let inert = ClientAppModel(composition: .inert())
        inert.start()
        XCTAssertNil(inert.browse, "No catalog until the client data layer (U4, slice 8)")
        XCTAssertNil(inert.detail)
        XCTAssertEqual(inert.session.route, .connect(cancellable: false))
        XCTAssertNil(inert.shell.scope)
    }

    /// Every composed screen draws, in a window as the app presents it, on the
    /// development library: the connection screen, then Home, Browse, Search
    /// and Account once signed in, and a detail page opened from Browse.
    @MainActor
    func testTheComposedAppDrawsItsScreens() async throws {
        let (app, cleanup) = try makeApp()
        defer { cleanup() }
        app.start()
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        let host = UIHostingController(rootView: FerrexClientRoot(app: app))
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true }
        await draw(host)
        XCTAssertEqual(app.session.route, .connect(cancellable: false))

        try await signIn(app)
        for destination in [NavDestination.home, .libraries, .search, .account] {
            app.shell.select(destination)
            await draw(host)
            XCTAssertEqual(app.shell.view.destination, destination)
        }
        app.shell.select(.libraries)
        let browse = try XCTUnwrap(app.browse)
        await browse.library.loadIfNeeded()
        await draw(host)
        let card = try XCTUnwrap(browse.library.currentPage?.cards.first)
        let route = try XCTUnwrap(browse.library.route(forCard: card.key))
        let navigator = PhoneShellBrowseNavigator(shell: app.shell)
        navigator.openDetail(route, title: card.title, caller: navigator.caller, leaving: nil)
        await draw(host)
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: route.item))
        XCTAssertGreaterThan(host.view.subviews.count, 0)
    }

    /// With a player whose owner can admit playback, Play is on: it opens the
    /// player and the shell's playback layer, and Back closes both and stops
    /// the owner. While the owner cannot admit playback, Rust's launch gate
    /// keeps Play off and says why in its own copy.
    @MainActor
    func testPlayOpensThePlayerOnceTheOwnerCanAdmitPlayback() async throws {
        let directory = try temporaryDirectory()
        let (preferences, suite) = makePreferences()
        defer {
            try? FileManager.default.removeItem(at: directory)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        var composition = ClientComposition.development(shellStore: FileShellStateStore(directory: directory),
                                                        clock: FixedClock(), preferences: preferences)
        let owner = FakePlaybackOwner()
        composition.makePlayback = { _ in owner }
        let app = ClientAppModel(composition: composition)
        app.start()
        try await signIn(app)
        let player = try XCTUnwrap(app.player)
        XCTAssertTrue((app.shell.playback as AnyObject?) === player, "the player fills the shell's playback slot")

        let browse = try XCTUnwrap(app.browse)
        let home = try XCTUnwrap(browse.home)
        await home.loadIfNeeded()
        let shelf = try XCTUnwrap(home.presentation.rows.first { $0.key == "development_movies" })
        let card = try XCTUnwrap(shelf.cards.first)
        let route = try XCTUnwrap(home.route(row: shelf.key, card: card.key))
        let navigator = PhoneShellBrowseNavigator(shell: app.shell)
        navigator.openDetail(route, title: card.title, caller: navigator.caller, leaving: nil)
        let detail = try XCTUnwrap(app.detail)
        let page = DetailPageModel(item: route.item, services: detail.services)
        await page.load()
        XCTAssertTrue(page.canLaunch, "a ready owner opens Rust's launch gate")

        owner.substrateReady = false
        page.refresh()
        XCTAssertFalse(page.canLaunch)
        let gate = launchGate(readiness: Readiness(networkActions: true, networkMessage: nil, substrate: false))
        guard case .blocked(_, let copy) = gate else { return XCTFail("the gate opened without a substrate") }
        XCTAssertEqual(page.launchBlocked, copy.en)

        owner.substrateReady = true
        page.refresh()
        let play = try XCTUnwrap(page.actions.layout.primary)
        await page.activate(play, shownAt: page.actions.revision)
        try await playerEventually { owner.plays.count == 1 }
        XCTAssertTrue(player.presented)
        XCTAssertNotNil(app.shell.view.playback, "the shell's playback layer opened over the page")
        let played = try XCTUnwrap(owner.plays.first)
        XCTAssertEqual(played.authority, app.shell.scope?.authority)
        XCTAssertEqual(played.kind, .movie)

        app.shell.back(.explicit)
        XCTAssertNil(app.shell.view.playback)
        XCTAssertFalse(player.presented)
        XCTAssertEqual(owner.stops, 1, "Back from the player stopped the owner")
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: route.item), "Back from the player returns to the page")

        // The same page plays again after Back, after the end of the file,
        // and Retry after a lost stream opens a new layer over it each time.
        await page.activate(try XCTUnwrap(page.actions.layout.primary), shownAt: page.actions.revision)
        try await playerEventually { owner.plays.count == 2 }
        XCTAssertNotNil(app.shell.view.playback, "Play after Back opened no layer")
        owner.phase = .ended
        try await playerEventually { player.cut.stage != nil }
        XCTAssertNotNil(app.shell.view.playback, "the page after the film belongs to the player")
        player.close()
        XCTAssertNil(app.shell.view.playback, "the end of the file left the layer open")

        await page.activate(try XCTUnwrap(page.actions.layout.primary), shownAt: page.actions.revision)
        try await playerEventually { owner.plays.count == 3 }
        XCTAssertNotNil(app.shell.view.playback, "Play after the end of the file opened no layer")
        owner.position = PlaybackPosition(seconds: 42, duration: 3_000, playing: true)
        owner.phase = .playing
        try await playerEventually { player.status == .playing }
        owner.position = nil
        owner.engine = nil
        owner.phase = .stopped(.streamFailed)
        try await playerEventually { player.canRetry }
        XCTAssertNil(app.shell.view.playback, "a failure keeps the panel but ends the layer")
        player.retry()
        try await playerEventually { owner.plays.count == 4 }
        XCTAssertEqual(owner.plays.last?.startMS, 42_000, "Retry continues from where the stream stopped")
        XCTAssertNotNil(app.shell.view.playback, "Retry opened no layer")
        player.close()
        XCTAssertNil(app.shell.view.playback)
        XCTAssertEqual(app.shell.view.top.surface, .detail(item: route.item))
    }

    // MARK: Helpers

    /// Lays the hosted app out, lets the tasks its views started run, and lays it out again.
    @MainActor
    private func draw(_ host: UIViewController) async {
        host.view.setNeedsLayout()
        host.view.layoutIfNeeded()
        for _ in 0..<50 { await Task.yield() }
        host.view.layoutIfNeeded()
    }

    @MainActor
    private func makeApp() throws -> (ClientAppModel, () -> Void) {
        let directory = try temporaryDirectory()
        let (preferences, suite) = makePreferences()
        let app = ClientAppModel(composition: .development(
            shellStore: FileShellStateStore(directory: directory), clock: FixedClock(), preferences: preferences))
        return (app, {
            try? FileManager.default.removeItem(at: directory)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        })
    }

    @MainActor
    private func signIn(_ app: ClientAppModel) async throws {
        await app.session.connect()
        app.session.usernameDraft = "alice"
        await app.session.signIn(password: "secret")
        XCTAssertEqual(app.session.route, .content)
    }

    @MainActor
    private func makePreferences() -> (UserDefaultsPreferenceStore, String) {
        let suite = "ferrex.integration.tests.\(UUID().uuidString)"
        return (UserDefaultsPreferenceStore(suiteName: suite), suite)
    }

    private func temporaryDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appending(path: "ClientIntegrationTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    /// Lets main-actor work the app scheduled (a confirmed action) run, up to a bound.
    @MainActor
    private func settle(until done: () -> Bool) async {
        for _ in 0..<1_000 where !done() {
            await Task.yield()
        }
    }
}
