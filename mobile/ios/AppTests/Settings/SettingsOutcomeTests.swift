import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// What the account pages report after writes whose answer did not arrive,
/// refreshes that fail or succeed, and answers for an account that is no
/// longer signed in.
final class SettingsOutcomeTests: XCTestCase {
    /// A removal whose answer did not arrive is decided from the list read
    /// back: this iPhone gone means its session ended; an unchanged device is
    /// "could not be confirmed", never "was not changed".
    @MainActor
    func testUncertainDeviceRemovalIsDecidedFromTheReadBack() async throws {
        let current = UUID()
        let source = SettingsUncertainDevicesSource()
        source.list = [AccountDevice(id: current.uuidString.lowercased(), name: "This iPhone", platform: "ios"),
                       AccountDevice(id: "0195f1c2-7a00-7000-8000-00000000beef", name: "TV", platform: "android")]
        let page = AccountDevicesPage(source: source, currentDeviceSessionID: current)
        await page.loadIfNeeded()

        source.appliesWrites = false
        await page.confirm(AccountDeviceRemoval(row: page.rows[1], trustOnly: false))
        XCTAssertEqual(page.notice, AccountPageNotice("The result could not be confirmed. Refresh before trying again.",
                                                      isError: true))
        XCTAssertFalse(page.mustSignIn)

        source.appliesWrites = true
        await page.confirm(AccountDeviceRemoval(row: page.rows[0], trustOnly: false))
        XCTAssertTrue(page.mustSignIn, "The read-back shows this iPhone's access is gone")
        XCTAssertEqual(page.notice?.isError, false)
        XCTAssertEqual(page.rows.count, 1)
    }

    /// A refresh that succeeds after a failed one clears the error notice.
    @MainActor
    func testASuccessfulRefreshClearsTheErrorNotice() async {
        let source = SettingsUncertainDevicesSource()
        source.list = [AccountDevice(id: "0195f1c2-7a00-7000-8000-00000000beef", name: "TV")]
        source.readFails = true
        let page = AccountDevicesPage(source: source, currentDeviceSessionID: nil)
        await page.reload()
        XCTAssertEqual(page.notice?.isError, true)
        source.readFails = false
        await page.reload()
        XCTAssertNil(page.notice)
        XCTAssertEqual(page.rows.count, 1)

        let admin = SettingsFakeAdministrationSource()
        admin.fails = true
        let users = AdministrationListPage(page: .users, source: admin)
        await users.reload()
        XCTAssertEqual(users.state, .failed)
        admin.fails = false
        await users.reload()
        XCTAssertEqual(users.state, .loaded)
        XCTAssertNil(users.notice)
    }

    /// A page drops an answer that arrives after the account changed.
    @MainActor
    func testPagesDropAnswersForAnAccountNoLongerCurrent() async {
        let source = SettingsUncertainDevicesSource()
        source.list = [AccountDevice(id: "0195f1c2-7a00-7000-8000-00000000beef", name: "TV")]
        let fence = SettingsFence()
        source.beforeRead = { fence.current = false }
        let page = AccountDevicesPage(source: source, currentDeviceSessionID: nil, isCurrent: { fence.current })
        await page.reload()
        XCTAssertTrue(page.rows.isEmpty, "The previous account's devices never show")
        XCTAssertNil(page.notice)
    }

    /// A failed refresh keeps the loaded overview, and with it Administration,
    /// and says so; the next successful refresh clears the line.
    @MainActor
    func testAFailedRefreshKeepsTheLoadedOverview() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view), connection: view)
        let service = SettingsFakeAccountService()
        service.overviewAnswer = .success(AccountOverview(username: "alice", permissions: AccountPermissions(roles: ["admin"])))
        let model = AccountSettingsModel(dependencies: AccountSettingsDependencies(preferences: store, session: session,
                                                                                    account: service))
        await model.loadOverview()
        XCTAssertFalse(model.administrationPages.isEmpty)
        service.overviewAnswer = .failure(.failed)
        await model.loadOverview()
        XCTAssertTrue(model.overviewRefreshFailed)
        XCTAssertFalse(model.administrationPages.isEmpty, "Administration stays through a failed refresh")
        if case .loaded = model.overview {} else { XCTFail("The loaded overview stays") }
        service.overviewAnswer = .success(AccountOverview(username: "alice"))
        await model.loadOverview()
        XCTAssertFalse(model.overviewRefreshFailed)
        XCTAssertFalse(model.playerOrientationEnabled, "Orientation is not offered before a player reads it")
    }

    /// Of two overlapping subtitle loads, only the newest writes the state.
    @MainActor
    func testOverlappingSubtitleLoadsKeepTheNewest() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let view = try settingsReadyConnectionView()
        let session = SettingsFakeSession(state: try settingsReadyState(view), connection: view)
        let service = SettingsGatedAccountService()
        let model = AccountSettingsModel(dependencies: AccountSettingsDependencies(preferences: store, session: session,
                                                                                    account: service))
        let first = Task { await model.loadSubtitleMode() }
        await waitUntil { service.waiting.count == 1 }
        let second = Task { await model.loadSubtitleMode() }
        await waitUntil { service.waiting.count == 2 }
        service.answer(1, with: .on)
        await second.value
        XCTAssertEqual(model.subtitles.mode, .on)
        XCTAssertFalse(model.subtitles.pending)
        service.answer(0, with: .auto)
        await first.value
        XCTAssertEqual(model.subtitles.mode, .on, "The late first load does not overwrite the newer answer")
        XCTAssertFalse(model.subtitles.pending)
    }

    @MainActor
    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        for _ in 0..<1_000 {
            if condition() { return }
            await Task.yield()
        }
        XCTFail("condition never held", file: file, line: line)
    }
}

/// Whether the account a page opened for is still signed in.
@MainActor
final class SettingsFence {
    var current = true
}

/// Devices whose writes report `.uncertain`; `appliesWrites` decides whether
/// the change happened anyway.
@MainActor
final class SettingsUncertainDevicesSource: AccountDevicesSource {
    var list: [AccountDevice] = []
    var appliesWrites = true
    var readFails = false
    var beforeRead: (@MainActor () -> Void)?

    func devices() async throws -> [AccountDevice] {
        beforeRead?()
        if readFails { throw AccountPageError.failed }
        return list
    }

    func rename(device id: String, to name: String) async throws {
        if appliesWrites, let index = list.firstIndex(where: { $0.id == id }) { list[index].name = name }
        throw AccountPageError.uncertain
    }

    func removeAccess(device id: String) async throws {
        if appliesWrites { list.removeAll { $0.id == id } }
        throw AccountPageError.uncertain
    }

    func forgetTrust(device id: String) async throws {
        if appliesWrites, let index = list.firstIndex(where: { $0.id == id }) { list[index].remembered = false }
        throw AccountPageError.uncertain
    }
}

/// Holds each subtitle load until the test answers it.
@MainActor
final class SettingsGatedAccountService: AccountServiceSource {
    private(set) var waiting: [CheckedContinuation<AccountSubtitleMode?, any Error>] = []
    private var answered: Set<Int> = []

    func overview() async throws -> AccountOverview { AccountOverview(username: "alice") }

    func subtitleMode() async throws -> AccountSubtitleMode? {
        try await withCheckedThrowingContinuation { continuation in
            waiting.append(continuation)
        }
    }

    func setSubtitleMode(_ mode: AccountSubtitleMode) async throws -> AccountSubtitleMode? { mode }

    func answer(_ index: Int, with mode: AccountSubtitleMode?) {
        guard answered.insert(index).inserted else { return }
        waiting[index].resume(returning: mode)
    }
}
