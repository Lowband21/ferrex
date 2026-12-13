import Foundation
import FerrexConnectFfi
import FerrexPresentationCore
import XCTest
#if canImport(UIKit)
import SwiftUI
import UIKit
#endif
@testable import FerrexClient
@testable import FerrexFoundation

extension TestPhone: TVPhoneSession, SessionTVPhone {
    func tvApproval(link: NativeTVLink?) throws -> NativeTVApproval {
        try NativeTVApproval(session: self, grant: XCTUnwrap(deviceGrant), link: link)
    }
    func sendToTV(invite: String, progress: (@MainActor (TvSetupUpdate) -> Void)?) async throws -> TvSetupUpdate? {
        setups += 1
        progress?(.connecting)
        if delay { await withCheckedContinuation { checkWait = $0 } }
        return setupReply
    }
    func sendDeviceRequest(_ request: NativeRequest, for grant: NativeDeviceGrant, authenticated: Bool) async throws -> NativeResponse {
        approvalRequests += 1
        throw NativeRequestError.unreachable
    }
    func deviceAccountName(for grant: NativeDeviceGrant) async throws -> String { "fixture" }
}

@MainActor
final class LinkFixture: ClientContentResolving {
    private(set) var targets: [ClientContentTarget] = []
    let runtime = FakeSessionRuntime()
    let session: SessionModel
    let shell = PhoneShellModel(store: nil, restoreReader: nil)
    let phone = TestPhone()
    let panels: ClientIntegrations
    let links: IncomingLinks
    let library = UUID().deviceWireID
    let media = UUID().deviceWireID
    var reads = 0
    var response: Surface?
    var hold = false
    var read: CheckedContinuation<Void, Never>?
    var playing = false
    @MainActor final class Clock { var instant = ContinuousClock.now }
    let clock = Clock()

    init() {
        runtime.phone = phone
        session = SessionModel(runtime: runtime)
        panels = ClientIntegrations(phone: phone)
        links = IncomingLinks(session: session, shell: shell, panels: panels, now: { [clock] in clock.instant })
        session.onStateChange = { [weak self] state in
            self?.panels.follow(state)
            self?.shell.follow(ShellSessionPhase(state))
            self?.links.follow(state)
        }
        links.resolver = self
        links.playing = { [weak self] in self?.playing ?? false }
    }

    func resolveContent(_ target: ClientContentTarget, for identity: NativeSessionIdentity) async throws -> Surface? {
        XCTAssertEqual(identity.authority, shell.scope?.authority)
        targets.append(target)
        reads += 1
        if hold { await withCheckedContinuation { read = $0 } }
        return response
    }

    func ready(login: NativeDeviceGrant? = nil, scope: NativeSessionScope = .full, allowed: Bool = true,
               generation: UUID? = nil, verifiedAt: String = "2026-12-05T00:00:00Z") {
        let login = login ?? phone.initial
        let account = login.account.deviceWireID
        phone.deviceGrant = scope == .full ? login : nil
        let access = AccessSnapshot(accountId: account, serverId: login.serverID.deviceWireID, policyRevision: 2,
                                    corpusRevision: 1, permittedLibraryIds: allowed ? [library] : [],
                                    verifiedAt: verifiedAt, expiresAt: "2026-12-05T01:00:00Z")
        let identity = NativeSessionIdentity(authority: Authority(account: account, server: login.server, epoch: login.epoch,
                                                                 corpusRevision: 1),
                                             access: access, deviceID: login.deviceID,
                                             deviceSessionID: login.deviceSessionID, loginGeneration: generation, scope: scope)
        runtime.publish(.ready(identity))
    }

    var tv: String { "ferrex://tv-authorize?version=1&server_id=\(phone.initial.serverID.deviceWireID)&code=ABCD2345" }
    var item: ItemKey { ItemKey(kind: .movie, media: media, series: nil, library: library) }
    var content: String {
        "ferrex://media?version=1&server_id=\(phone.initial.serverID.deviceWireID)&kind=movie&media_id=\(media)&library_id=\(library)"
    }
    var collection: String {
        "ferrex://collection?version=1&server_id=\(phone.initial.serverID.deviceWireID)&collection_id=\(media)"
    }

    func invite() throws -> String {
        let json: [String: Any] = ["version": 1, "endpoint_key": "58" + String(repeating: "66", count: 31),
                                   "addresses": ["127.0.0.1:1234"], "secret": String(repeating: "01", count: 16)]
        let encoded = try JSONSerialization.data(withJSONObject: json).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return "ferrex://tv-setup/v1/" + encoded
    }
}

@MainActor
final class IncomingLinksTests: XCTestCase {
    private func settle(_ done: () -> Bool) async {
        for _ in 0..<200 where !done() { await Task.yield() }
        XCTAssertTrue(done())
    }

    func testDebugDumpsDoNotExpandPrivateLinkValues() async throws {
        let fixture = LinkFixture()
        let direct = try SessionFixtures.directLink()
        let input = try SessionConnectionInput.validate(direct).get()
        let invite = try fixture.invite()
        let values: [Any] = [
            input, try XCTUnwrap(PhoneLink(direct)), try XCTUnwrap(PhoneLink(fixture.tv)),
            try XCTUnwrap(PhoneLink(fixture.collection)), try XCTUnwrap(TVSetupInvite(invite)),
            SessionConnectionProblem.insecureAddress(suggestion: "https://router.local"),
            SessionServerChoice(current: direct), SessionRoute.signIn(server: direct),
            SessionActivity.signingIn(server: direct), SessionRecoveryAction.returnToServer(direct),
            SessionContentKey(SessionFixtures.identity(account: fixture.media, server: direct)),
        ]
        var log = ""
        print(values, to: &log)
        debugPrint(values, to: &log)
        dump(values, to: &log)
        for secret in ["ferrex://", "router.local", "ABCD2345", fixture.media, fixture.phone.initial.serverID.uuidString] {
            XCTAssertFalse(log.localizedCaseInsensitiveContains(secret))
        }
    }

    func testConnectionReviewPopulatesExistingPickerWithoutDialing() async throws {
        let fixture = LinkFixture()
        fixture.ready()
        let link = try SessionFixtures.directLink()
        fixture.links.receive(link)
        XCTAssertEqual(fixture.links.notice, .connection)
        XCTAssertNil(fixture.session.serverChoice)
        XCTAssertEqual(fixture.session.serverDraft, "")
        fixture.links.reviewConnection()
        XCTAssertNotNil(fixture.session.serverChoice)
        let expected = try connectionProfile(input: link)
        let proposed = try connectionProfile(input: fixture.session.serverDraft)
        XCTAssertEqual(proposed.identity, expected.identity)
        XCTAssertEqual(proposed.savedEndpoint, expected.savedEndpoint)
        XCTAssertTrue(fixture.runtime.calls.isEmpty)
        fixture.session.cancelServerChoice()
        XCTAssertTrue(fixture.session.serverDraft.isEmpty)
        XCTAssertNotNil(fixture.session.content)
        for raw in [link + "?", link + "#x", "ferrex://connect/v1/", "https://example.org",
                    "ferrex://tv-setup/v1/invalid", "ferrex://server/1", "\n" + link] {
            XCTAssertNil(PhoneLink(raw))
        }
    }

    func testContentWaitsForLoginAndResolvesOnTheRealShellWithoutStartingPlayback() async {
        let fixture = LinkFixture()
        fixture.response = .detail(item: fixture.item)
        fixture.links.receive(fixture.content)
        XCTAssertEqual(fixture.links.notice, .needsLogin)
        XCTAssertEqual(fixture.reads, 0)
        fixture.runtime.publish(.signedOut(server: fixture.phone.initial.server, reason: .noSession))
        fixture.runtime.publish(.authenticating(server: fixture.phone.initial.server))
        fixture.ready(scope: .playback)
        await settle { fixture.links.notice == nil }
        XCTAssertEqual(fixture.reads, 1)
        XCTAssertEqual(fixture.shell.view.top.surface, .detail(item: fixture.item))
        fixture.response = .collectionMembers(collection: fixture.media)
        fixture.links.receive(fixture.collection)
        await settle { fixture.links.notice == nil }
        XCTAssertEqual(fixture.shell.view.top.surface, fixture.response)
        XCTAssertEqual(fixture.reads, 2)
        XCTAssertEqual(fixture.targets, [.media(fixture.item), .collection(BrowseID(fixture.media)!)])
    }

    func testContentLinkWaitsForRestoreEvenWhenTheReadNeedsRetry() async {
        let store = ShellMemoryStore()
        let fixture = LinkFixture()
        fixture.ready()
        let saved = PhoneShellModel(store: store, restoreReader: ShellRecordingReader())
        let phase = ShellSessionPhase(fixture.session.state)
        saved.follow(phase)
        saved.select(.libraries)
        XCTAssertTrue(saved.open(.detail(item: fixture.item)))
        saved.saveState()
        XCTAssertGreaterThan(store.writes, 0)

        // The relaunch starts its own authenticated read before link intake.
        let shell = PhoneShellModel(store: store, restoreReader: ShellRecordingReader([.fail]))
        shell.follow(phase)
        let links = IncomingLinks(session: fixture.session, shell: shell, panels: fixture.panels)
        links.resolver = fixture
        XCTAssertEqual(shell.view.restore, .resolving)
        fixture.response = .collectionMembers(collection: fixture.media)
        links.receive(fixture.collection)
        XCTAssertEqual(links.notice, .waiting)
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .failed)
        links.resume()
        await Task.yield()
        XCTAssertEqual(links.notice, .waiting)
        XCTAssertEqual(fixture.reads, 0)

        shell.retryRestore()
        links.resume()
        await shell.settle()
        XCTAssertEqual(shell.view.restore, .idle)
        XCTAssertEqual(shell.view.top.surface, .detail(item: fixture.item))
        links.resume()
        await settle { links.notice == nil }
        XCTAssertEqual(fixture.reads, 1)
        XCTAssertEqual(shell.view.top.surface, fixture.response)
    }

    func testAnotherLoginForTheSameDeviceCannotResumeAnEarlierLink() async throws {
        let fixture = LinkFixture()
        let first = UUID()
        fixture.ready(generation: first)
        fixture.playing = true
        fixture.links.receive(fixture.content)
        XCTAssertEqual(fixture.links.notice, .waiting)
        fixture.ready(generation: first, verifiedAt: "2026-12-05T00:01:00Z")
        XCTAssertEqual(fixture.links.notice, .waiting)
        fixture.ready(generation: UUID())
        fixture.playing = false
        fixture.links.resume()
        await Task.yield()
        XCTAssertNil(fixture.links.notice)
        XCTAssertEqual(fixture.reads, 0)
        XCTAssertEqual(fixture.shell.view.top.surface, .root)

        fixture.links.receive(try SessionFixtures.directLink())
        XCTAssertEqual(fixture.links.notice, .connection)
        fixture.ready(generation: UUID())
        fixture.links.reviewConnection()
        XCTAssertNil(fixture.links.notice)
        XCTAssertNil(fixture.session.serverChoice)
        XCTAssertTrue(fixture.session.serverDraft.isEmpty)
        XCTAssertTrue(fixture.runtime.calls.isEmpty)
    }

    func testExpiredOrWrongServerAndLibraryNeverReachResolver() async {
        let fixture = LinkFixture()
        fixture.links.receive(fixture.content)
        fixture.clock.instant = fixture.clock.instant.advanced(by: .seconds(121))
        fixture.ready()
        XCTAssertEqual(fixture.links.notice, .expired)
        fixture.links.receive(fixture.content.replacingOccurrences(of: fixture.phone.initial.serverID.deviceWireID,
                                                                  with: UUID().deviceWireID))
        XCTAssertEqual(fixture.links.notice, .wrongServer)
        fixture.ready(allowed: false)
        fixture.links.receive(fixture.content)
        XCTAssertEqual(fixture.links.notice, .blocked)
        fixture.links.receive(fixture.tv)
        fixture.panels.background()
        fixture.ready(scope: .playback)
        fixture.links.receive(fixture.tv)
        XCTAssertEqual(fixture.links.notice, .needsPassword)
        XCTAssertNil(fixture.panels.panel)
        XCTAssertEqual(fixture.reads, 0)
    }

    func testLateResolverCannotReplaceNavigationOrCrossLoginAccessAndCancellation() async {
        for change in 0...6 {
            let fixture = LinkFixture()
            fixture.ready()
            fixture.response = .detail(item: fixture.item)
            fixture.hold = true
            fixture.links.receive(fixture.content)
            await settle { fixture.read != nil }
            switch change {
            case 0: fixture.shell.select(.search)
            case 1: fixture.ready(login: fixture.phone.replacement(account: UUID()))
            case 2: fixture.runtime.publish(.signedOut(server: fixture.phone.initial.server, reason: .signedOut))
            case 3: fixture.ready(allowed: false)
            case 4: fixture.links.clear()
            case 5: fixture.ready(generation: UUID())
            default: fixture.runtime.publish(.expired(server: fixture.phone.initial.server))
            }
            let caller = fixture.shell.view.caller
            fixture.read?.resume()
            for _ in 0..<8 { await Task.yield() }
            XCTAssertEqual(fixture.shell.view.caller, caller)
            XCTAssertNotEqual(fixture.shell.view.top.surface, fixture.response)
            XCTAssertNil(fixture.links.notice)
        }
    }

    func testPendingResolutionEndsOnScopeChangeOrDeadlineWithoutAnotherScreenTakingOver() async {
        for expired in [true, false] {
            let fixture = LinkFixture()
            fixture.ready()
            fixture.hold = true
            fixture.response = .detail(item: fixture.item)
            let caller = fixture.shell.view.caller
            fixture.links.receive(fixture.content)
            await settle { fixture.read != nil }
            if expired {
                fixture.clock.instant = fixture.clock.instant.advanced(by: .seconds(120))
            } else {
                fixture.ready(scope: .playback)
            }
            fixture.read?.resume()
            await settle { fixture.links.notice != .opening }
            if expired { XCTAssertEqual(fixture.links.notice, .expired) }
            else { XCTAssertNil(fixture.links.notice) }
            XCTAssertEqual(fixture.shell.view.caller, caller)
            XCTAssertEqual(fixture.shell.view.top.surface, .root)
            XCTAssertEqual(fixture.reads, 1)
        }
    }

    func testLocalPresentationBlocksNewAndResolvingLinksButPlaybackStillDefers() async {
        let fixture = LinkFixture()
        fixture.ready()
        fixture.links.presentingLocalSheet = { true }
        fixture.links.receive(fixture.tv)
        XCTAssertEqual(fixture.links.notice, .busy)
        XCTAssertNil(fixture.panels.panel)
        fixture.links.receive(fixture.content)
        XCTAssertEqual(fixture.links.notice, .busy)
        XCTAssertEqual(fixture.reads, 0)

        fixture.links.presentingLocalSheet = { false }
        fixture.response = .detail(item: fixture.item)
        fixture.hold = true
        fixture.links.receive(fixture.content)
        await settle { fixture.read != nil }
        fixture.links.presentingLocalSheet = { true }
        fixture.read?.resume()
        await settle { fixture.links.notice == nil }
        XCTAssertEqual(fixture.shell.view.top.surface, .root)

        fixture.playing = true
        fixture.links.receive(fixture.tv)
        XCTAssertEqual(fixture.links.notice, .waiting)
        XCTAssertNil(fixture.panels.panel)
        fixture.playing = false
        fixture.links.presentingLocalSheet = { false }
        fixture.links.resume()
        guard case .tv(let review) = fixture.panels.panel else { return XCTFail("Expected TV review") }
        XCTAssertEqual(review.suggestedCode?.value, "ABCD2345")
        XCTAssertEqual(fixture.phone.approvalRequests, 0)
    }

    #if canImport(UIKit)
    func testReceivingWindowBlocksIntakeUntilTheLocalSheetIsDismissed() async {
        let app = ClientAppModel(composition: .inert())
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        let host = UIHostingController(rootView: FerrexClientRoot(app: app))
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true }
        host.view.layoutIfNeeded()
        await settle { host.view.window === window }

        let local = UIViewController()
        local.modalPresentationStyle = .fullScreen
        host.present(local, animated: false)
        await settle { app.links.presentingLocalSheet() }
        let fixture = LinkFixture()
        app.links.receive(fixture.tv)
        XCTAssertEqual(app.links.notice, .busy)
        XCTAssertTrue(host.presentedViewController === local)
        local.dismiss(animated: false)
        await settle { !app.links.presentingLocalSheet() }
        app.links.receive(fixture.tv)
        XCTAssertEqual(app.links.notice, .needsLogin)
        XCTAssertNil(app.integrations.panel)
    }
    #endif

    func testPlayerDeferralAndResolverCannotSubstituteAnotherDestination() async {
        let fixture = LinkFixture()
        fixture.ready()
        fixture.playing = true
        fixture.response = .collectionMembers(collection: fixture.media)
        fixture.links.receive(fixture.content)
        XCTAssertEqual(fixture.links.notice, .waiting)
        XCTAssertEqual(fixture.reads, 0)
        fixture.playing = false
        fixture.links.resume()
        await settle { fixture.links.notice == .missing }
        XCTAssertEqual(fixture.shell.view.top.surface, .root)
        fixture.response = nil
        fixture.links.receive(fixture.content)
        await settle { fixture.links.notice == .missing }
        XCTAssertEqual(fixture.reads, 2)
    }

    func testTVSetupRequiresConfirmationAndCannotApproveOrSwitchServers() async throws {
        let fixture = LinkFixture()
        fixture.ready()
        let invite = try fixture.invite()
        fixture.links.receive(invite)
        guard case .setup(let setup) = fixture.panels.panel else { return XCTFail("no invite") }
        XCTAssertEqual(fixture.phone.setups, 0)
        fixture.phone.setupReply = .signIn(authorize: fixture.tv)
        setup.confirm()
        setup.confirm()
        await settle { if case .tv = fixture.panels.panel { return true }; return false }
        guard case .tv(let approval) = fixture.panels.panel else { return XCTFail("no sign-in") }
        XCTAssertEqual(approval.step, .input)
        XCTAssertEqual(approval.suggestedCode?.value, "ABCD2345")
        XCTAssertEqual(fixture.phone.approvalRequests, 0)
        XCTAssertEqual(fixture.phone.setups, 1)
        fixture.panels.panel = nil
        XCTAssertEqual(approval.step, .closed)
        fixture.links.receive(invite)
        guard case .setup(let other) = fixture.panels.panel else { return XCTFail("no second invite") }
        fixture.phone.setupReply = .signIn(authorize: LinkFixture().tv)
        other.confirm()
        await settle { other.step == .failed }
        XCTAssertEqual(fixture.phone.approvalRequests, 0)
    }

    func testTVSetupCannotTransferConnectionAfterDeadlineOrGrantChange() async throws {
        let fixture = LinkFixture()
        fixture.ready()
        let invite = try XCTUnwrap(TVSetupInvite(fixture.invite()))
        let expired = TVSetupModel(phone: fixture.phone, grant: fixture.phone.initial, invite: invite,
                                   deadline: ContinuousClock.now.advanced(by: .seconds(-1))) { _ in XCTFail(); return false }
        expired.confirm()
        XCTAssertEqual(expired.step, .expired)
        let replaced = TVSetupModel(phone: fixture.phone, grant: fixture.phone.initial, invite: invite,
                                    deadline: ContinuousClock.now.advanced(by: .seconds(60))) { _ in XCTFail(); return false }
        fixture.phone.deviceGrant = fixture.phone.replacement()
        replaced.confirm()
        XCTAssertEqual(replaced.step, .closed)
        XCTAssertEqual(fixture.phone.setups, 0)
    }

    func testDelayedTVHandoffCannotReopenAfterSignOut() async throws {
        let fixture = LinkFixture()
        fixture.ready()
        fixture.phone.delay = true
        fixture.phone.setupReply = .signIn(authorize: fixture.tv)
        fixture.links.receive(try fixture.invite())
        guard case .setup(let setup) = fixture.panels.panel else { return XCTFail("no invite") }
        setup.confirm()
        await settle { fixture.phone.checkWait != nil }
        fixture.runtime.publish(.signedOut(server: fixture.phone.initial.server, reason: .signedOut))
        fixture.phone.checkWait?.resume()
        await Task.yield()
        XCTAssertEqual(setup.step, .closed)
        XCTAssertNil(fixture.panels.panel)
        XCTAssertEqual(fixture.phone.approvalRequests, 0)
    }
}
