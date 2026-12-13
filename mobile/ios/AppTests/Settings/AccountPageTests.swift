import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class AccountPageTests: XCTestCase {
    /// Android's profile rules: nothing saves until something changed; a new
    /// password needs the current one and a matching confirmation; a changed
    /// password means signing in again; passwords never outlive a save.
    @MainActor
    func testProfileSavesOnlyConfirmedChangesAndSignsInAgainAfterAPasswordChange() async {
        let source = SettingsFakeProfileSource()
        let page = AccountProfilePage(source: source)
        XCTAssertFalse(page.canSave)
        await page.loadIfNeeded()
        XCTAssertEqual(page.state, .loaded)
        XCTAssertEqual(page.displayName, "Alice")
        XCTAssertFalse(page.canSave, "Nothing changed")

        page.displayName = "  Alice Liddell "
        XCTAssertTrue(page.canSave)
        page.newPassword = "new-secret"
        XCTAssertFalse(page.canSave, "A new password needs its confirmation and the current password")
        page.confirmPassword = "new-secrets"
        XCTAssertTrue(page.passwordsDiffer)
        page.confirmPassword = "new-secret"
        XCTAssertFalse(page.passwordsDiffer)
        XCTAssertFalse(page.canSave)
        page.currentPassword = "old-secret"
        XCTAssertTrue(page.canSave)

        source.saveAnswer = .success(.passwordChanged)
        await page.save()
        XCTAssertEqual(source.saves.count, 1)
        XCTAssertEqual(source.saves.first?.name, "Alice Liddell")
        XCTAssertEqual(source.saves.first?.password, AccountPasswordChange(current: "old-secret", new: "new-secret"))
        XCTAssertTrue(page.mustSignIn)
        XCTAssertEqual(page.notice, AccountPageNotice("Password changed. Sign in again."))
        XCTAssertEqual([page.currentPassword, page.newPassword, page.confirmPassword], ["", "", ""])
        XCTAssertFalse(page.canSave, "Nothing more is saved once the session must sign in again")
    }

    /// A rename saves the server's answer; a refused or uncertain password
    /// change keeps the name draft, and an uncertain one means signing in again.
    @MainActor
    func testProfileRefusalsAndUncertainPasswordChanges() async {
        let source = SettingsFakeProfileSource()
        let page = AccountProfilePage(source: source)
        await page.reload()
        page.displayName = "Al"
        source.saveAnswer = .success(.saved(AccountProfile(username: "alice", displayName: "Al")))
        await page.save()
        XCTAssertEqual(page.profile?.displayName, "Al")
        XCTAssertEqual(page.notice, AccountPageNotice("Profile saved."))
        XCTAssertNil(source.saves.last?.password)

        page.displayName = "Alicia"
        page.currentPassword = "wrong"
        page.newPassword = "n"
        page.confirmPassword = "n"
        source.saveAnswer = .failure(.refused)
        await page.save()
        XCTAssertEqual(page.displayName, "Alicia")
        XCTAssertTrue(page.notice?.isError == true)
        XCTAssertFalse(page.mustSignIn)
        XCTAssertEqual(page.newPassword, "")

        page.currentPassword = "right"
        page.newPassword = "n"
        page.confirmPassword = "n"
        source.saveAnswer = .failure(.uncertain)
        await page.save()
        XCTAssertTrue(page.mustSignIn)
        XCTAssertEqual(page.notice, AccountPageNotice("The password result is uncertain. Sign in to check it.", isError: true))
    }

    /// Device rows name this iPhone from the session's device-session id, use
    /// a short unique identifier (the full id on a collision), and removal asks
    /// first with Android's wording; removing this iPhone ends the session.
    @MainActor
    func testDeviceRowsIdentifyThisDeviceAndAskBeforeRemoval() async throws {
        let current = UUID()
        let other = "0195f1c2-7a00-7000-8000-00000000c0de"
        let twin = "1195f1c2-7a00-7000-8000-00000000c0de"
        let source = SettingsFakeDevicesSource()
        source.list = [
            AccountDevice(id: current.uuidString.lowercased(), name: "Alice's iPhone", platform: "ios",
                          lastActivity: Date(timeIntervalSince1970: 1_790_000_000)),
            AccountDevice(id: other, name: " ", platform: "android", remembered: true),
            AccountDevice(id: twin, name: "Old TV", platform: "Fridge", revoked: true,
                          lastSeen: Date(timeIntervalSince1970: 1_780_000_000)),
        ]
        let page = AccountDevicesPage(source: source, currentDeviceSessionID: current)
        await page.loadIfNeeded()
        XCTAssertEqual(page.rows.map(\.isCurrent), [true, false, false])
        let this = page.rows[0]
        XCTAssertEqual(this.identifier, "…" + String(current.uuidString.lowercased().replacingOccurrences(of: "-", with: "").suffix(12)))
        XCTAssertEqual(this.detail, "iOS · Device \(this.identifier)")
        XCTAssertEqual(this.activityLabel, "Last active")
        XCTAssertEqual(page.rows[1].title, "Unnamed device")
        XCTAssertEqual(page.rows[1].identifier, other, "A shared suffix shows the full id")
        XCTAssertEqual(page.rows[2].identifier, twin)
        XCTAssertEqual(page.rows[2].detail, "Platform unavailable · Device \(twin)")
        XCTAssertEqual(page.rows[2].activityLabel, "Last seen")
        XCTAssertEqual(page.rows[2].status, "Revoked")

        page.requestRemoval(of: page.rows[2], trustOnly: false)
        XCTAssertNil(page.removal, "A revoked device has nothing to remove")
        page.requestRemoval(of: this, trustOnly: true)
        XCTAssertNil(page.removal, "Only a remembered device has trust to forget")

        page.requestRemoval(of: page.rows[1], trustOnly: true)
        let forget = try XCTUnwrap(page.removal)
        XCTAssertEqual(forget.title, "Forget trusted device?")
        XCTAssertEqual(forget.message, "Unnamed device\nAndroid · Device \(other)\n\n"
            + "Forget this account’s remembered trust on the device and end its sessions there.")
        XCTAssertEqual(source.changes, [])
        await page.confirm(forget)
        XCTAssertEqual(source.changes, ["trust:\(other)"])
        XCTAssertEqual(page.notice, AccountPageNotice("Trust forgotten."))
        XCTAssertFalse(page.mustSignIn)

        page.requestRemoval(of: page.rows[0], trustOnly: false)
        let remove = try XCTUnwrap(page.removal)
        XCTAssertEqual(remove.message, "Alice's iPhone\nThis device\n\(this.detail)\n\n"
            + "Remove this account’s access to the device and end its sessions there.\n"
            + "Your current session will end. Sign in with your password to continue.")
        await page.confirm(remove)
        XCTAssertEqual(source.changes, ["trust:\(other)", "remove:\(current.uuidString.lowercased())"])
        XCTAssertTrue(page.mustSignIn)

        let unknown = AccountDevicesPage(source: source, currentDeviceSessionID: nil)
        await unknown.reload()
        unknown.requestRemoval(of: unknown.rows[0], trustOnly: false)
        XCTAssertTrue(try XCTUnwrap(unknown.removal).message.hasSuffix("\nIf you are using this device, you will be signed out."))
    }

    /// A rename is trimmed, sent only when it changes, and reloads the list.
    @MainActor
    func testDeviceRenameSendsOnlyRealChanges() async {
        let source = SettingsFakeDevicesSource()
        source.list = [AccountDevice(id: "d1", name: "Phone", platform: "ios")]
        let page = AccountDevicesPage(source: source, currentDeviceSessionID: nil)
        await page.reload()
        await page.rename(page.rows[0], to: "  Phone ")
        await page.rename(page.rows[0], to: "   ")
        XCTAssertEqual(source.changes, [])
        let original = page.rows[0]
        await page.rename(original, to: " Kitchen phone ")
        await page.rename(original, to: "Stale edit")
        XCTAssertEqual(source.changes, ["rename:d1:Kitchen phone"])
        XCTAssertEqual(page.rows[0].device.name, "Kitchen phone")
        XCTAssertEqual(page.notice, AccountPageNotice("Device name saved."))
    }

    /// A session is signed out only after confirmation, then the list reloads.
    @MainActor
    func testSignInsSignOutOnlyAfterConfirmation() async throws {
        let source = SettingsFakeSignInsSource()
        let page = AccountSignInsPage(source: source)
        await page.loadIfNeeded()
        XCTAssertEqual(page.signIns.map(\.id), ["s1", "s2"])
        page.requestSignOut(page.signIns[1])
        let pending = try XCTUnwrap(page.pendingSignOut)
        XCTAssertEqual(source.signedOut, [])
        page.isConfirmingSignOut = false
        XCTAssertNil(page.pendingSignOut)
        await page.confirmSignOut(pending)
        XCTAssertEqual(source.signedOut, ["s2"])
        XCTAssertEqual(page.signIns.map(\.id), ["s1"])
        XCTAssertEqual(page.notice, AccountPageNotice("Session signed out."))
    }

    /// The administration lists filter users as Android does and label
    /// permissions and libraries the same way.
    @MainActor
    func testAdministrationListsFilterAndLabel() async {
        let source = SettingsFakeAdministrationSource()
        let users = AdministrationListPage(page: .users, source: source)
        await users.loadIfNeeded()
        XCTAssertEqual(users.filteredUsers.count, 2)
        users.query = "LIDD"
        XCTAssertEqual(users.filteredUsers.map(\.id), ["u1"])
        users.query = "bob"
        XCTAssertEqual(users.filteredUsers.map(\.id), ["u2"])
        XCTAssertEqual(AdministrationListPage.userTitle(source.userList[1]), "bob")
        XCTAssertEqual(AdministrationListPage.userDetail(source.userList[1]), "@bob · No roles · Inactive")
        XCTAssertEqual(AdministrationListPage.userDetail(source.userList[0]), "@alice · admin, viewer")
        XCTAssertEqual(AdministrationListPage.permissionLabel("users:manage_roles"), "Users manage roles")

        let libraries = AdministrationListPage(page: .libraries, source: source)
        await libraries.reload()
        XCTAssertEqual(libraries.libraries.map { AdministrationListPage.libraryDetail($0) }, ["movies · Enabled", "series · Disabled"])
        let roles = AdministrationListPage(page: .roles, source: source)
        await roles.reload()
        XCTAssertEqual(roles.roles.map(\.name), ["admin"])

        source.fails = true
        let failing = AdministrationListPage(page: .users, source: source)
        await failing.reload()
        XCTAssertEqual(failing.state, .failed)
        XCTAssertEqual(failing.notice, AccountPageNotice("Could not load users. Pull to refresh.", isError: true))
    }

    /// Without a source a page stays the explicit seam; with one, pages are
    /// fenced to the account they were opened for, and "Sign in again" uses
    /// the lifecycle's own Sign out.
    @MainActor
    func testPagesAreFencedToTheirAccountAndUnavailableWithoutASource() throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let deviceSession = UUID()
        let session = SettingsFakeSession(state: try settingsReadyState(view, account: "alice", deviceSessionID: deviceSession),
                                          connection: view)
        let unwired = AccountSettingsModel(dependencies: AccountSettingsDependencies(preferences: store, session: session))
        XCTAssertNil(unwired.profileSource)
        XCTAssertNil(unwired.devicesSource)
        XCTAssertNil(unwired.signInsSource)
        XCTAssertNil(unwired.administrationSource)

        let model = AccountSettingsModel(dependencies: AccountSettingsDependencies(
            preferences: store, session: session, profile: SettingsFakeProfileSource(),
            devices: SettingsFakeDevicesSource(), signIns: SettingsFakeSignInsSource(),
            administration: SettingsFakeAdministrationSource()))
        XCTAssertNotNil(model.profileSource)
        XCTAssertEqual(model.deviceSessionID, deviceSession)
        let fence = model.accountFence()
        XCTAssertTrue(fence())
        session.state = try settingsReadyState(view, account: "bob")
        XCTAssertFalse(fence(), "A page opened for Alice ignores answers once Bob is signed in")
        XCTAssertTrue(model.accountFence()())

        model.signInAgain()
        XCTAssertEqual(session.performed, [.signOut])
        session.connection = nil
        model.signInAgain()
        XCTAssertEqual(session.performed, [.signOut], "Only a listed Sign out is sent")
        session.state = .signedOut(server: "https://ferrex.test", reason: .signedOut)
        XCTAssertFalse(model.accountFence()())
        XCTAssertNil(model.deviceSessionID)
    }
}
