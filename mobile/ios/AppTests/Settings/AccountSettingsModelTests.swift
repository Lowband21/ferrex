import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class AccountSettingsModelTests: XCTestCase {
    @MainActor
    private func makeModel(session: SettingsFakeSession?, account: SettingsFakeAccountService = SettingsFakeAccountService(),
                           library: SettingsFakeLibrary? = nil, diagnostics: (any DiagnosticsSource)? = nil,
                           store: UserDefaultsPreferenceStore, tv: (@MainActor () -> Void)? = nil) -> AccountSettingsModel {
        AccountSettingsModel(dependencies: AccountSettingsDependencies(
            preferences: store, session: session, account: account, library: library,
            diagnostics: diagnostics ?? UnavailableDiagnosticsSource(),
            build: AppBuildInfo(version: "0.47.0", build: "360"), notices: ThirdPartyNotice.bundled(fontFiles: []),
            openPINSetup: tv, openTVAuthorization: tv))
    }

    @MainActor
    func testPINLoginDoesNotInheritAdminOrTVApprovalFromTheSameAccount() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view), connection: view)
        let identity = try XCTUnwrap(session.state.identity)
        let source = SettingsFakeAccountService()
        source.overviewAnswer = .success(AccountOverview(username: "fixture", permissions: .init(roles: ["admin"])))
        var openings = 0
        let model = makeModel(session: session, account: source, store: store, tv: { openings += 1 })
        await model.bindCurrentAccount()
        XCTAssertFalse(model.administrationPages.isEmpty)
        let current = model.accountFence()
        session.state = .ready(NativeSessionIdentity(authority: identity.authority, access: identity.access,
                                                     deviceID: identity.deviceID, deviceSessionID: identity.deviceSessionID,
                                                     scope: .playback))
        XCTAssertFalse(current())
        XCTAssertFalse(model.accountFence()())
        XCTAssertFalse(model.canManageAccount)
        XCTAssertTrue(model.administrationPages.isEmpty)
        XCTAssertFalse(model.canOpenPINSetup)
        model.openPINSetupFlow()
        XCTAssertFalse(model.canOpenTVAuthorization)
        model.openTVAuthorizationFlow()
        XCTAssertEqual(openings, 0)
    }

    /// App & connection shows exactly the shared lifecycle's recovery actions
    /// (from a real Rust replay) in its order and copy, minus Sign out (on the
    /// hub) and Quit; destructive ones ask first and run only once confirmed.
    @MainActor
    func testConnectionActionsAreTheSharedLifecycleActions() throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view), connection: view)
        let model = makeModel(session: session, store: store)

        let expected = view.actions.filter { $0.kind != .signOut && $0.kind != .quit }
        XCTAssertFalse(expected.isEmpty)
        XCTAssertEqual(model.connectionActions, expected)
        XCTAssertEqual(model.signOutAction, view.actions.first { $0.kind == .signOut })
        XCTAssertEqual(model.connectionStatus, view.status.short)
        XCTAssertEqual(model.serverLabel, "ferrex.test")
        XCTAssertNil(model.statusText, "A signed-in hub shows no status line")

        XCTAssertTrue(view.actions.contains { $0.kind == .changeServer && $0.availability == .enabled })
        model.request(.changeServer)
        let change = try XCTUnwrap(model.confirmation)
        XCTAssertEqual(change.action, .connection(.changeServer))
        XCTAssertEqual(change.title, "Change server?")
        XCTAssertEqual(session.performed, [], "Nothing runs before confirmation")
        model.cancelConfirmation()
        XCTAssertNil(model.confirmation)
        XCTAssertEqual(session.performed, [])

        model.request(.signOut)
        let signOut = try XCTUnwrap(model.confirmation)
        XCTAssertEqual(signOut.message, view.actions.first { $0.kind == .signOut }?.detail.en)
        model.confirm(signOut)
        XCTAssertNil(model.confirmation)
        XCTAssertEqual(session.performed, [.signOut])

        if view.actions.contains(where: { $0.kind == .clearCache && $0.availability == .enabled }) {
            model.request(.clearCache)
            let clear = try XCTUnwrap(model.confirmation, "Clear cache removes this iPhone's resume positions: it asks first")
            XCTAssertEqual(clear.title, "Clear cache?")
            XCTAssertEqual(session.performed, [.signOut])
            model.confirm(clear)
            XCTAssertEqual(session.performed, [.signOut, .clearCache])
        }
        XCTAssertFalse(view.actions.contains { $0.kind == .retry })
        model.request(.retry)
        model.request(.quit)
        XCTAssertFalse(session.performed.contains(.retry), "An action the lifecycle did not list is never sent")
        XCTAssertFalse(session.performed.contains(.quit))
    }

    /// Pages form one stack that returns to its caller; another account (or
    /// signing out) starts again at the hub with nothing of the previous account.
    @MainActor
    func testPagesReturnToTheirCallerAndResetForAnotherAccount() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view, account: "alice"), connection: view)
        let account = SettingsFakeAccountService()
        account.overviewAnswer = .success(AccountOverview(username: "alice", displayName: "Alice"))
        let model = makeModel(session: session, account: account, store: store)

        await model.bindCurrentAccount()
        XCTAssertEqual(model.title, "Alice")
        model.open(.appAndConnection)
        model.open(.about)
        model.open(.notice("vlckit"))
        model.back()
        XCTAssertEqual(model.path, [.appAndConnection, .about])
        await model.bindCurrentAccount()
        XCTAssertEqual(model.path, [.appAndConnection, .about], "The same account keeps its place")

        account.overviewAnswer = .success(AccountOverview(username: "bob"))
        session.state = try settingsReadyState(view, account: "bob")
        await model.bindCurrentAccount()
        XCTAssertEqual(model.path, [])
        XCTAssertEqual(model.title, "bob")

        model.open(.diagnostics)
        session.state = .signedOut(server: "https://ferrex.test", reason: .signedOut)
        await model.bindCurrentAccount()
        XCTAssertEqual(model.path, [])
        XCTAssertEqual(model.overview, .idle)
        XCTAssertFalse(model.isSignedIn)
        XCTAssertEqual(model.title, "Account")
    }

    /// Administration entries follow the account's permissions (Android's
    /// gating); the TV entry shows only when the app can open TV approval.
    @MainActor
    func testHubEntriesFollowPermissionsAndCapabilities() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view), connection: view)
        let account = SettingsFakeAccountService()
        let tvOpened = SettingsCallCounter()
        let model = makeModel(session: session, account: account, store: store, tv: { tvOpened.count += 1 })

        await model.bindCurrentAccount()
        XCTAssertEqual(model.overview, .unavailable)
        XCTAssertEqual(model.administrationPages, [])
        XCTAssertTrue(model.canOpenTVAuthorization)
        model.openTVAuthorizationFlow()
        XCTAssertEqual(tvOpened.count, 1)

        let cases: [(AccountPermissions, [AdministrationPage])] = [
            (AccountPermissions(), []),
            (AccountPermissions(granted: ["libraries:read"]), []),
            (AccountPermissions(granted: ["libraries:scan"]), [.libraries]),
            (AccountPermissions(granted: ["users:read"]), [.users]),
            (AccountPermissions(granted: ["users:update"]), []),
            (AccountPermissions(granted: ["server:read_settings"]), [.security]),
            (AccountPermissions(roles: ["admin"]), [.users, .roles, .security, .libraries]),
            // Every right over accounts does not make an administrator.
            (AccountPermissions(granted: ["users:read", "users:create", "users:update", "users:delete",
                                          "users:manage_roles", "libraries:create"]),
             [.users, .roles, .libraries]),
        ]
        for (permissions, pages) in cases {
            account.overviewAnswer = .success(AccountOverview(username: "alice", permissions: permissions))
            await model.loadOverview()
            XCTAssertEqual(model.administrationPages, pages, "\(permissions)")
        }

        let unwired = makeModel(session: nil, account: account, store: store, tv: { tvOpened.count += 1 })
        XCTAssertFalse(unwired.canOpenTVAuthorization)
        unwired.openTVAuthorizationFlow()
        XCTAssertEqual(tvOpened.count, 1)
    }

    /// Android's subtitle flow: load the saved mode; a save changes the
    /// selection only when the server confirms it; failures say what to do.
    @MainActor
    func testSubtitlePreferenceLoadsSavesAndRefusesUnconfirmedAnswers() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view), connection: view)
        let account = SettingsFakeAccountService()
        let model = makeModel(session: session, account: account, store: store)

        await model.loadSubtitleMode()
        XCTAssertEqual(model.subtitles.mode, .auto)
        XCTAssertFalse(model.subtitles.pending)
        XCTAssertNil(model.subtitles.message)

        await model.selectSubtitleMode(.off)
        XCTAssertEqual(model.subtitles.mode, .off)
        XCTAssertEqual(account.saved, [.off])

        account.saveAnswer = { _ in .success(.on) }
        await model.selectSubtitleMode(.auto)
        XCTAssertEqual(model.subtitles.mode, .off)
        XCTAssertEqual(model.subtitles.message, "The preference was not confirmed. Refresh to check.")

        account.saveAnswer = { _ in .failure(.failed) }
        await model.selectSubtitleMode(.on)
        XCTAssertNil(model.subtitles.mode)
        XCTAssertEqual(model.subtitles.message, "Could not save subtitle preferences. Refresh to check.")
        await model.selectSubtitleMode(.auto)
        XCTAssertEqual(account.saved, [.off, .auto, .on], "Without a known mode nothing is sent")

        account.subtitleAnswer = .success(nil)
        await model.loadSubtitleMode()
        XCTAssertEqual(model.subtitles.message, "Subtitle preferences require an updated server.")

        account.subtitleAnswer = .failure(.unavailable)
        await model.loadSubtitleMode()
        XCTAssertTrue(model.subtitles.unavailable)
        XCTAssertNil(model.subtitles.mode)
    }

    /// The server is back: a preference that could not be read is read again.
    /// A refusal is an answer, and a save that failed is only checked.
    @MainActor
    func testAnUnreadSubtitlePreferenceIsReadAgainOnceTheServerIsBack() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view), connection: view)
        let account = SettingsFakeAccountService()
        account.overviewAnswer = .success(AccountOverview(username: "alice"))
        let model = makeModel(session: session, account: account, store: store)

        account.subtitleAnswer = .failure(.failed)
        await model.loadSubtitleMode()
        XCTAssertEqual(model.subtitles.message, "Could not load subtitle preferences.")
        account.subtitleAnswer = .success(.on)
        await model.restored()
        XCTAssertEqual(model.subtitles.mode, .on)
        XCTAssertNil(model.subtitles.message)

        account.saveAnswer = { _ in .failure(.failed) }
        await model.selectSubtitleMode(.off)
        XCTAssertNil(model.subtitles.mode)
        await model.restored()
        XCTAssertEqual(model.subtitles.mode, .on)
        XCTAssertEqual(account.saved, [.off])

        account.subtitleAnswer = .failure(.denied)
        await model.loadSubtitleMode()
        account.subtitleAnswer = .success(.on)
        await model.restored()
        XCTAssertEqual(model.subtitles.message, "Could not load subtitle preferences.")
    }

    /// An answer that arrives after the account changed is dropped.
    @MainActor
    func testAnswersForAPreviousAccountAreDropped() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let alice = try settingsReadyState(view, account: "alice")
        let bob = try settingsReadyState(view, account: "bob")
        let session = SettingsFakeSession(state: alice, connection: view)
        let account = SettingsFakeAccountService()
        account.overviewAnswer = .success(AccountOverview(username: "alice"))
        let model = makeModel(session: session, account: account, store: store)
        account.beforeAnswer = { session.state = bob }

        await model.loadSubtitleMode()
        XCTAssertNil(model.subtitles.mode, "Alice's subtitle mode never shows for Bob")
        session.state = alice
        await model.loadOverview()
        if case .loaded = model.overview { XCTFail("Alice's overview never shows for Bob") }
        session.state = alice
        account.beforeAnswer = nil
        await model.loadOverview()
        XCTAssertEqual(model.overview, .loaded(AccountOverview(username: "alice")))
    }

    @MainActor
    func testPINReloginDropsFullAccessPagesAndAnswersForTheSameUser() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let full = try settingsReadyState(view)
        let identity = try XCTUnwrap(full.identity)
        let viewing = NativeSessionState.ready(NativeSessionIdentity(
            authority: identity.authority, access: identity.access, deviceID: identity.deviceID,
            deviceSessionID: identity.deviceSessionID, scope: .playback))
        let session = SettingsFakeSession(state: full, connection: view)
        let account = SettingsFakeAccountService()
        let tv = SettingsCallCounter()
        let model = makeModel(session: session, account: account, store: store, tv: { tv.count += 1 })
        let preferences = model.accountScope
        let isCurrent = model.accountFence()
        let admin = AccountOverview(username: "alice", permissions: AccountPermissions(roles: ["admin"]))
        account.overviewAnswer = .success(admin)
        await model.bindCurrentAccount()
        XCTAssertTrue(model.administrationPages.contains(.users))
        model.open(.administration(.users))
        account.beforeAnswer = { session.state = viewing }
        await model.loadSubtitleMode()
        XCTAssertNil(model.subtitles.mode)
        XCTAssertFalse(isCurrent())
        XCTAssertEqual(model.accountScope, preferences)
        model.openTVAuthorizationFlow()
        XCTAssertEqual(tv.count, 0)
        XCTAssertTrue(model.administrationPages.isEmpty)
        model.bindAccountIfNeeded()
        XCTAssertTrue(model.path.isEmpty)
        XCTAssertEqual(model.overview, .idle)
        XCTAssertFalse(model.subtitles.pending)

        session.state = full
        await model.loadOverview()
        if case .loaded = model.overview { XCTFail("full-access overview crossed the switch") }
        account.beforeAnswer = nil
        await model.bindCurrentAccount()
        XCTAssertEqual(model.overview, .loaded(admin))
        XCTAssertTrue(model.administrationPages.isEmpty)
        XCTAssertFalse(model.canManageAccount)
        XCTAssertFalse(model.canOpenTVAuthorization)
        for route in [SettingsRoute.devices, .sessions, .profile, .administration(.users)] { model.open(route) }
        XCTAssertTrue(model.path.isEmpty)
    }

    /// Before integration wires a session, the destination says so and offers
    /// only device-local settings; nothing account-backed is attempted.
    @MainActor
    func testUnwiredDestinationShowsExplicitSeams() async {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let account = SettingsFakeAccountService()
        let model = makeModel(session: nil, account: account, store: store)

        await model.bindCurrentAccount()
        await model.loadSubtitleMode()
        XCTAssertFalse(model.isSignedIn)
        XCTAssertEqual(model.statusText, "Sign-in is not connected in this build.")
        XCTAssertEqual(model.connectionActions, [])
        XCTAssertNil(model.signOutAction)
        XCTAssertEqual(model.overview, .idle)
        XCTAssertEqual(model.subtitles, SubtitlePreferenceState())
        XCTAssertNil(model.libraryStatus)
        XCTAssertEqual(account.saved, [])
        XCTAssertEqual(model.build.versionText, "Version 0.47.0 (360)")
        XCTAssertEqual(model.notice(id: "ferrex"), .ferrex)
        XCTAssertEqual(model.notice(id: "vlckit"), .vlcKit)
        XCTAssertNil(model.notice(id: "missing"))
    }

    /// The player orientation is a device preference: it survives a new model
    /// (a relaunch) and does not depend on the account.
    @MainActor
    func testPlayerOrientationIsStoredForTheDevice() throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let model = makeModel(session: nil, store: store)
        XCTAssertEqual(model.playerOrientation.choice, .landscape)
        model.choosePlayerOrientation(.followDevice)
        XCTAssertEqual(model.playerOrientation, PlayerOrientationPreference(locked: false, orientation: .landscapeRight))

        let view = try settingsReadyConnectionView()
        let signedIn = makeModel(session: SettingsFakeSession(state: try settingsReadyState(view), connection: view),
                                 store: UserDefaultsPreferenceStore(suiteName: suite))
        XCTAssertEqual(signedIn.playerOrientation.choice, .followDevice)
        signedIn.choosePlayerOrientation(.portrait)
        XCTAssertEqual(store.value(SettingsPreferenceKeys.playerOrientation).choice, .portrait)
    }

    /// So is the limit for mobile data, which begins without one and can be taken back.
    @MainActor
    func testTheMobileDataLimitIsStoredForTheDevice() {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let model = makeModel(session: nil, store: store)
        XCTAssertNil(model.mobileDataLimit)
        model.chooseMobileDataLimit(4_000_000)
        XCTAssertEqual(makeModel(session: nil, store: UserDefaultsPreferenceStore(suiteName: suite)).mobileDataLimit, 4_000_000)
        model.chooseMobileDataLimit(nil)
        XCTAssertNil(makeModel(session: nil, store: UserDefaultsPreferenceStore(suiteName: suite)).mobileDataLimit)
    }

    /// The next episode begins by itself, as on the other devices, until this one says otherwise.
    @MainActor
    func testAutoplayIsOnUntilThisDeviceTurnsItOff() throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let model = makeModel(session: nil, store: store)
        XCTAssertTrue(model.autoplaysNextEpisode)
        model.autoplayNextEpisode(false)
        XCTAssertFalse(model.autoplaysNextEpisode)
        let view = try settingsReadyConnectionView()
        let signedIn = makeModel(session: SettingsFakeSession(state: try settingsReadyState(view), connection: view),
                                 store: UserDefaultsPreferenceStore(suiteName: suite))
        XCTAssertFalse(signedIn.autoplaysNextEpisode, "it is a choice of the device, not of an account")
        XCTAssertFalse(PlayerHarness(preferences: signedIn.preferences).controller.autoplays, "the player asks for it")
        signedIn.autoplayNextEpisode(true)
        XCTAssertTrue(store.value(SettingsPreferenceKeys.autoplayNextEpisode))
        XCTAssertTrue(PlayerHarness().controller.autoplays)
    }

    /// Library data follows Android's copy; clearing asks first and refresh
    /// goes to the data layer.
    @MainActor
    func testLibraryDataCopyAndActions() throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let library = SettingsFakeLibrary()
        let model = makeModel(session: nil, library: library, store: store)

        let copy: [(SettingsLibraryStatus, String, Bool)] = [
            (.empty, "No library information downloaded for this selection.", false),
            (.syncing, "Downloading library information…", true),
            (.fresh(titles: 12), "12 titles downloaded.", false),
            (.staleOffline, "Offline — downloaded library information remains available. Refresh after reconnecting.", false),
            (.seriesIncomplete(completed: 3, expected: 9, syncing: true, paused: false),
             "3 of 9 series downloaded. Download in progress…", true),
            (.seriesIncomplete(completed: 3, expected: 9, syncing: false, paused: true),
             "3 of 9 series downloaded. Download paused. Refresh to continue.", false),
            (.seriesIncomplete(completed: 3, expected: 9, syncing: false, paused: false),
             "3 of 9 series downloaded. Refresh to finish downloading.", false),
            (.needsRepair, "Downloaded library information needs repair. Refresh to try again.", false),
            (.failed, "Library information could not be refreshed. Try again or open Diagnostics.", false),
        ]
        for (status, text, progress) in copy {
            XCTAssertEqual(status.summary, text)
            XCTAssertEqual(status.showsProgress, progress, text)
        }

        model.refreshLibrary()
        XCTAssertEqual(library.refreshes, 1)
        model.requestClearLibraryData()
        let clear = try XCTUnwrap(model.confirmation)
        XCTAssertEqual(clear.action, .clearLibraryData)
        XCTAssertEqual(library.clears, 0)
        model.confirm(clear)
        XCTAssertEqual(library.clears, 1)
        library.canClearSelected = false
        model.requestClearLibraryData()
        XCTAssertNil(model.confirmation)
    }
}
