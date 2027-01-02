import Foundation
import XCTest
import FerrexPresentationCore
import FerrexFoundation
@testable import FerrexClient

@MainActor
private final class VisitSession: AccountSettingsSession {
    var state = NativeSessionState.noServer(nil)
    var connection: ConnectionView? { nil }
    func perform(_ action: ConnectionActionKind) {}
}

@MainActor
private final class VisitAccount: AccountServiceSource {
    var failure: AccountServiceError?
    private(set) var reads = 0
    func overview() async throws -> AccountOverview {
        reads += 1
        if let failure { throw failure }
        return AccountOverview(username: "Operator", permissions: AccountPermissions(roles: ["admin"]))
    }
    func subtitleMode() async throws -> AccountSubtitleMode? { .on }
    func setSubtitleMode(_ mode: AccountSubtitleMode) async throws -> AccountSubtitleMode? { mode }
}

final class AccountVisitTests: XCTestCase {
    @MainActor
    func testCatalogScanPreservesDeviceEditButNewAccessRetiresThePage() async throws {
        let session = VisitSession()
        let source = SettingsFakeDevicesSource()
        let login = UUID()
        func identity(_ snapshot: NativeSessionIdentity, generation: UUID, registration: UUID? = nil) -> NativeSessionIdentity {
            NativeSessionIdentity(authority: snapshot.authority, access: snapshot.access, deviceID: snapshot.deviceID,
                                  deviceSessionID: registration ?? snapshot.deviceSessionID, loginGeneration: generation)
        }
        let owner = identity(CorpusSession.identity(), generation: login)
        let id = owner.deviceSessionID.uuidString.lowercased()
        source.list = [AccountDevice(id: id, name: "Phone", platform: "ios")]
        session.state = .ready(owner)
        let model = AccountSettingsModel(dependencies: AccountSettingsDependencies(session: session, account: VisitAccount(),
                                                                                  devices: source))
        await model.bindCurrentAccount()
        model.open(.devices)
        let active = model.accountFence()
        let page = AccountDevicesPage(source: source, currentDeviceSessionID: owner.deviceSessionID, isCurrent: active)
        await page.reload()
        let row = try XCTUnwrap(page.rows.first)
        let scan = CorpusSession.identity(corpus: 12, permitted: [CorpusSession.shows, CorpusSession.movies])
        let scanned = identity(scan, generation: login)
        session.state = .ready(scanned)
        model.bindAccountIfNeeded()
        XCTAssertNotEqual(LibraryScope(owner), LibraryScope(scanned))
        XCTAssertTrue(active())
        XCTAssertEqual(model.path, [.devices])
        await page.rename(row, to: "Kitchen phone")
        XCTAssertEqual(page.rows.first?.device.name, "Kitchen phone")
        XCTAssertEqual(source.changes, ["rename:\(id):Kitchen phone"])
        let renamed = try XCTUnwrap(page.rows.first)

        for changed in [
            identity(CorpusSession.identity(corpus: 12, permitted: [CorpusSession.movies]), generation: login),
            identity(CorpusSession.identity(policy: 8, corpus: 12), generation: login),
            identity(scan, generation: login, registration: UUID()),
            identity(scan, generation: UUID()),
        ] {
            session.state = .ready(scanned)
            model.bindAccountIfNeeded()
            let before = model.accountFence()
            session.state = .ready(changed)
            model.bindAccountIfNeeded()
            XCTAssertFalse(before())
            XCTAssertFalse(active())
            XCTAssertTrue(model.path.isEmpty)
            await page.rename(renamed, to: "Retired edit")
        }
        XCTAssertEqual(source.changes, ["rename:\(id):Kitchen phone"])
    }

    @MainActor
    func testWithdrawalResetsEvenAnUnmountedAccountPageAndInvalidatesItsConfirmations() async throws {
        let session = VisitSession()
        let account = VisitAccount()
        let owner = CorpusSession.identity()
        session.state = .ready(owner)
        let model = AccountSettingsModel(dependencies: AccountSettingsDependencies(session: session, account: account))
        await model.bindCurrentAccount()
        model.open(.administration(.security))
        let preference = model.accountScope
        let current = model.accountFence()
        XCTAssertTrue(current())
        XCTAssertFalse(model.path.isEmpty)
        session.state = .connecting(server: owner.server)
        model.bindAccountIfNeeded()
        session.state = .ready(owner)
        model.bindAccountIfNeeded()
        XCTAssertFalse(current())
        XCTAssertEqual(model.accountScope, preference)
        XCTAssertTrue(model.path.isEmpty)
        XCTAssertTrue(model.administrationPages.isEmpty)
        await model.bindCurrentAccount()
        XCTAssertTrue(model.administrationPages.contains(.security))
        let second = model.accountFence()
        session.state = .ready(CorpusSession.identity(policy: 18))
        model.bindAccountIfNeeded()
        XCTAssertFalse(second())
        XCTAssertEqual(model.accountScope, preference)
        XCTAssertTrue(model.administrationPages.isEmpty)
    }

    @MainActor
    func testDenialWithdrawsAdministrationAndPlaybackCannotRegainItThroughARefresh() async throws {
        let session = VisitSession()
        let account = VisitAccount()
        let owner = CorpusSession.identity()
        session.state = .ready(owner)
        let model = AccountSettingsModel(dependencies: AccountSettingsDependencies(session: session, account: account))
        await model.bindCurrentAccount()
        XCTAssertTrue(model.administrationPages.contains(.security))
        account.failure = .failed
        await model.loadOverview()
        XCTAssertTrue(model.overviewRefreshFailed)
        XCTAssertTrue(model.administrationPages.contains(.security))
        account.failure = nil
        await model.restored()
        XCTAssertFalse(model.overviewRefreshFailed, "The server is back")
        XCTAssertEqual(account.reads, 3)
        await model.restored()
        XCTAssertEqual(account.reads, 3, "Nothing was left unread")
        account.failure = .denied
        await model.loadOverview()
        XCTAssertTrue(model.administrationPages.isEmpty)
        await model.restored()
        XCTAssertEqual(account.reads, 4, "A refusal is an answer")
        account.failure = nil
        session.state = .ready(NativeSessionIdentity(authority: owner.authority, access: owner.access, deviceID: owner.deviceID,
                                                     deviceSessionID: owner.deviceSessionID, scope: .playback))
        await model.bindCurrentAccount()
        XCTAssertFalse(model.canManageAccount)
        XCTAssertTrue(model.administrationPages.isEmpty)
        await model.loadSubtitleMode()
        XCTAssertEqual(model.subtitles.mode, .on)
    }
}
