import Foundation
import XCTest
import FerrexPresentationCore
@testable import FerrexFoundation
@testable import FerrexClient

/// Exercise the app's session hooks and production recorder with synthetic
/// sessions, without constructing a product owner or making a connection.
@MainActor
final class PhoneCompositionTests: XCTestCase {
    private func identity(_ grant: NativeDeviceGrant, scope: NativeSessionScope = .full,
                          generation: UUID? = nil, verifiedAt: String = "2026-12-05T00:00:00Z") -> NativeSessionIdentity {
        let user = grant.account.deviceWireID
        let access = AccessSnapshot(accountId: user, serverId: grant.serverID.deviceWireID,
                                    policyRevision: grant.policyRevision, corpusRevision: 1,
                                    permittedLibraryIds: [], verifiedAt: verifiedAt,
                                    expiresAt: "2026-12-05T01:00:00Z")
        return NativeSessionIdentity(
            authority: Authority(account: user, server: grant.server, epoch: grant.epoch, corpusRevision: 1),
            access: access, deviceID: grant.deviceID, deviceSessionID: grant.deviceSessionID,
            loginGeneration: generation, scope: scope)
    }

    func testOnlyTheClientWithAnExportHandlerAdvertisesDiagnostics() async {
        let client = LiveSessionRuntime.productIdentity(deviceName: "Test phone")
        XCTAssertTrue(client.capabilities.canExportDiagnostics)
        XCTAssertFalse(client.capabilities.canQuit)
        XCTAssertFalse(NativeClientIdentity.phoneCapabilities.canExportDiagnostics)
        XCTAssertFalse(NativeClientIdentity.engineering.capabilities.canExportDiagnostics)
    }

    func testOnlyTheCurrentGrantCanContinueDeviceEditsOrShareAPreviousRecording() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (preferences, suite) = makeSettingsStore()
        defer {
            try? FileManager.default.removeItem(at: root)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        let phone = TestPhone()
        let initial = identity(phone.initial)
        let runtime = FakeSessionRuntime(state: .ready(initial))
        runtime.phone = phone
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil,
            restoreReader: nil, preferences: preferences, makeData: { _ in ClientData() },
            makeDiagnostics: { PhoneDiagnostics(temporaryDirectory: root) }))
        app.start()
        let first = app.account.accountFence()
        XCTAssertTrue(first())
        app.account.open(.devices)
        let log = try XCTUnwrap(app.diagnostics?.log)
        log.record(.playbackFailed)
        // Account presents its own native share, independently of recovery.
        let tv = "ferrex://tv-authorize?version=1&server_id=\(phone.initial.serverID.deviceWireID)&code=1234ABCD"
        app.account.requestClearDiagnostics()
        app.links.receive(tv)
        XCTAssertEqual(app.links.notice, .busy)
        XCTAssertNil(app.integrations.panel)
        app.account.cancelClearDiagnostics()
        let job = try XCTUnwrap(app.account.beginExportDiagnostics())
        app.links.receive(tv)
        XCTAssertEqual(app.links.notice, .busy)
        XCTAssertNil(app.integrations.panel)
        await job.value
        let share = try XCTUnwrap(app.account.diagnosticsExport)
        app.links.receive(tv)
        XCTAssertEqual(app.links.notice, .busy)
        XCTAssertNil(app.integrations.panel)
        XCTAssertEqual(app.account.diagnosticsExport, share)
        XCTAssertTrue(FileManager.default.fileExists(atPath: share.url.path))
        XCTAssertEqual(phone.approvalRequests, 0)
        let previous = initial.access
        let access = AccessSnapshot(accountId: previous.accountId, serverId: previous.serverId,
                                    policyRevision: previous.policyRevision, corpusRevision: previous.corpusRevision,
                                    permittedLibraryIds: [UUID().uuidString.lowercased()],
                                    verifiedAt: previous.verifiedAt, expiresAt: previous.expiresAt)
        runtime.publish(.ready(NativeSessionIdentity(authority: initial.authority, access: access,
                                                     deviceID: initial.deviceID, deviceSessionID: initial.deviceSessionID)))
        XCTAssertFalse(first())
        XCTAssertTrue(app.account.path.isEmpty)
        XCTAssertTrue(app.account.accountFence()())
        XCTAssertNil(app.account.diagnosticsExport)
        XCTAssertFalse(FileManager.default.fileExists(atPath: share.url.path))
        XCTAssertEqual(log.snapshot().counts.playback, 0)
    }

    func testInterruptedSignOutRetiresOldWorkButPreservesALinkOpenedForTheNextLogin() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (preferences, suite) = makeSettingsStore()
        defer {
            try? FileManager.default.removeItem(at: root)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        let phone = TestPhone()
        let server = phone.initial.server
        let link = "ferrex://tv-authorize?version=1&server_id=\(phone.initial.serverID.deviceWireID)&code="
        let runtime = FakeSessionRuntime(state: .ready(identity(phone.initial, generation: UUID())))
        runtime.phone = phone
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil,
            restoreReader: nil, preferences: preferences, makeData: { _ in ClientData() },
            makeDiagnostics: { PhoneDiagnostics(temporaryDirectory: root) }))
        app.start()
        let visit = app.account.accountFence()
        let log = try XCTUnwrap(app.diagnostics?.log)
        let oldEvent = log.eventReceiver()
        app.links.playing = { true }
        app.links.receive(link + "1234ABCD")
        XCTAssertEqual(app.links.notice, .waiting)
        log.record(.playbackPlaying)
        await app.account.exportDiagnostics()
        let share = try XCTUnwrap(app.account.diagnosticsExport)

        // The driver stops before remote revocation. A locked Keychain can
        // leave the gate in recovery without a signed-out notification.
        runtime.logoutStates = [.idle(server: server)]
        runtime.logoutError = SessionSignOutProblem.secureStorageUnavailable
        runtime.whileRunning = { [weak runtime] in
            XCTAssertFalse(visit())
            XCTAssertNil(app.links.notice)
            XCTAssertNil(app.account.diagnosticsExport)
            XCTAssertFalse(FileManager.default.fileExists(atPath: share.url.path))
            oldEvent(.playbackFailed)
            XCTAssertEqual(log.snapshot().counts.playback, 0)
            app.links.receive(link + "2345BCDE")
            XCTAssertEqual(app.links.notice, .busy)
            runtime?.publish(.failed(.secureStorageUnavailable))
        }
        phone.deviceGrant = nil
        await app.session.signOut()
        runtime.whileRunning = nil
        XCTAssertEqual(app.session.route, .recovery(.secureStorageUnavailable))

        // The old shell remains retired during authentication. This new
        // handoff was requested only after sign-out had finished.
        app.links.playing = { false }
        runtime.publish(.signedOut(server: server, reason: .noSession))
        app.links.receive(link + "3456CDEF")
        XCTAssertEqual(app.links.notice, .needsLogin)
        runtime.publish(.authenticating(server: server))
        XCTAssertEqual(app.links.notice, .needsLogin)
        XCTAssertNil(app.integrations.panel)
        let next = phone.replacement(account: UUID())
        phone.deviceGrant = next
        runtime.publish(.ready(identity(next, generation: UUID())))
        guard case .tv(let review) = app.integrations.panel else { return XCTFail("Missing new TV review") }
        XCTAssertEqual(review.suggestedCode?.value, "3456CDEF")
        XCTAssertEqual(review.grant, next)
        XCTAssertEqual(phone.approvalRequests, 0)
        XCTAssertNil(app.account.diagnosticsExport)
        XCTAssertEqual(log.snapshot().counts.playback, 0)
    }

    func testSameRegistrationRetainsAShareThroughRenewalButNotAnotherLogin() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (preferences, suite) = makeSettingsStore()
        defer {
            try? FileManager.default.removeItem(at: root)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        let phone = TestPhone()
        let login = UUID()
        let runtime = FakeSessionRuntime(state: .ready(identity(phone.initial, generation: login)))
        runtime.phone = phone
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil,
            restoreReader: nil, preferences: preferences, makeData: { _ in ClientData() },
            makeDiagnostics: { PhoneDiagnostics(temporaryDirectory: root) }))
        app.start()
        app.account.open(.devices)
        let visit = app.account.accountFence()
        let binding = try XCTUnwrap(app.account.accountBinding)
        var dumpText = ""
        dump([binding], to: &dumpText)
        dump(runtime.state, to: &dumpText)
        for marker in [login, phone.initial.account, phone.initial.serverID, phone.initial.deviceID] {
            XCTAssertFalse(dumpText.localizedCaseInsensitiveContains(marker.uuidString))
        }
        let log = try XCTUnwrap(app.diagnostics?.log)
        log.record(.playbackFailed)
        await app.account.exportDiagnostics()
        let share = try XCTUnwrap(app.account.diagnosticsExport)
        runtime.publish(.ready(identity(phone.initial, generation: login, verifiedAt: "2026-12-05T00:01:00Z")))
        XCTAssertTrue(visit())
        XCTAssertEqual(app.account.path, [.devices])
        XCTAssertEqual(app.account.diagnosticsExport, share)
        XCTAssertTrue(FileManager.default.fileExists(atPath: share.url.path))
        XCTAssertEqual(log.snapshot().counts.playback, 1)

        // An old exchange can finish on another login with identical authority.
        let replacement = identity(phone.initial, generation: UUID())
        runtime.response = NativeResponse(status: 503)
        runtime.beforeReply = { [weak runtime] in runtime?.publish(.ready(replacement)) }
        let request = NativeRequest(path: "api/v1/probe")
        _ = try await app.session.send(request)
        XCTAssertFalse(log.snapshot().app.contains(.requestFailed))
        XCTAssertFalse(visit())
        XCTAssertTrue(app.account.path.isEmpty)
        XCTAssertNil(app.account.diagnosticsExport)
        XCTAssertFalse(FileManager.default.fileExists(atPath: share.url.path))
        XCTAssertEqual(log.snapshot().counts.playback, 0)

        runtime.beforeReply = { log.clear(); throw NativeRequestError.unreachable }
        do {
            _ = try await app.session.send(request)
            XCTFail("Expected an interrupted exchange")
        } catch NativeRequestError.unreachable {}
        XCTAssertTrue(log.snapshot().app.isEmpty)
        runtime.beforeReply = nil
        _ = try await app.session.send(request)
        XCTAssertEqual(log.snapshot().app, [.requestFailed])
    }

    /// The app asks for the look by itself, again and again. The recording that people share is not for that.
    func testFailedQuestionsAboutTheLookAreNotRecorded() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (preferences, suite) = makeSettingsStore()
        defer {
            try? FileManager.default.removeItem(at: root)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        let runtime = FakeSessionRuntime(state: .ready(SessionFixtures.identity()))
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil,
            restoreReader: nil, preferences: preferences, makeData: { _ in ClientData() },
            makeDiagnostics: { PhoneDiagnostics(temporaryDirectory: root) },
            looks: LookFiles(directory: root.appendingPathComponent("Look"))))
        app.start()
        let log = try XCTUnwrap(app.diagnostics?.log)
        let look = try XCTUnwrap(app.look)
        let before = log.snapshot().app
        for status in [404, 403, 503, 0] {
            runtime.response = NativeResponse(status: status)
            if status == 0 { runtime.beforeReply = { throw NativeRequestError.unreachable } }
            let asked = runtime.calls.count
            let watch = Task { await look.watch() }
            for _ in 0..<1_000 where runtime.calls.count == asked { try await Task.sleep(for: .milliseconds(2)) }
            XCTAssertEqual(runtime.calls.dropFirst(asked), [.send("api/v1/users/me/look")])
            watch.cancel()
            await watch.value
        }
        XCTAssertEqual(log.snapshot().app, before)
        _ = try? await app.session.send(NativeRequest(path: "api/v1/probe"))
        XCTAssertEqual(log.snapshot().app, before + [.requestInterrupted])
    }

    func testPhoneEntriesAndRecoveryRetireWhenAuthorityChanges() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (preferences, suite) = makeSettingsStore()
        defer {
            PlaybackDiagnostics.install(nil)
            try? FileManager.default.removeItem(at: directory)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        let phone = TestPhone()
        let runtime = FakeSessionRuntime()
        runtime.phone = phone
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil,
            restoreReader: nil, preferences: preferences, makeData: { _ in ClientData() },
            makeDiagnostics: { PhoneDiagnostics(temporaryDirectory: directory, sources: .playback) }))
        app.start()
        let log = try XCTUnwrap(app.diagnostics?.log)
        XCTAssertTrue(app.links.resolver === app)
        XCTAssertFalse(app.account.canOpenPINSetup)
        XCTAssertFalse(app.account.canOpenTVAuthorization)
        XCTAssertTrue(app.account.diagnostics.isAvailable)

        // A recovery share must end when a user signs in, even with no
        // previous shell scope. A delayed completion cannot re-open it.
        runtime.publish(.signedOut(server: "first-fixture", reason: .noSession))
        runtime.emit(.exportDiagnostics)
        await app.account.exportDiagnostics()
        let initial = try XCTUnwrap(app.account.diagnosticsExport)
        runtime.publish(.connecting(server: phone.initial.server))
        XCTAssertNil(app.account.diagnosticsExport)
        XCTAssertFalse(FileManager.default.fileExists(atPath: initial.url.path))
        XCTAssertNil(app.integrations.panel)
        runtime.publish(.signedOut(server: phone.initial.server, reason: .noSession))
        runtime.emit(.exportDiagnostics)
        log.record(.playbackFailed)
        await app.account.exportDiagnostics()
        let recovery = try XCTUnwrap(app.account.diagnosticsExport)
        XCTAssertTrue(FileManager.default.fileExists(atPath: recovery.url.path))
        let initialLogin = identity(phone.initial)
        runtime.publish(.ready(initialLogin))
        XCTAssertNil(app.integrations.panel)
        XCTAssertNil(app.account.diagnosticsExport)
        XCTAssertFalse(FileManager.default.fileExists(atPath: recovery.url.path))
        XCTAssertEqual(log.snapshot().counts.playback, 0)
        XCTAssertTrue(app.account.canOpenPINSetup)
        XCTAssertTrue(app.account.canOpenTVAuthorization)
        app.account.openPINSetupFlow()
        guard case .pin = app.integrations.panel else { return XCTFail("PIN setup did not open") }
        app.integrations.background()
        XCTAssertNil(app.integrations.panel)
        app.account.openTVAuthorizationFlow()
        guard case .tv(let approval) = app.integrations.panel else { return XCTFail("TV review did not open") }
        XCTAssertEqual(approval.step, .input)
        XCTAssertEqual(phone.approvalRequests, 0)
        app.integrations.panel = nil
        XCTAssertEqual(approval.step, .closed)

        let probes = PlaybackDiagnostics.shared
        let delayed = try XCTUnwrap(probes.begin(.ticket))
        let download = try XCTUnwrap(probes.begin(.firstRangeBody, engine: .local))
        download.finish(body: .oneMiB)
        runtime.emit(.exportDiagnostics)
        guard case .diagnostics = app.integrations.panel else { return XCTFail("Expected a privacy review") }
        XCTAssertNil(app.account.diagnosticsExport)
        log.record(.playbackFailed)
        await app.account.exportDiagnostics()
        let share = try XCTUnwrap(app.account.diagnosticsExport)
        let archive = try Data(contentsOf: share.url)
        XCTAssertNotNil(archive.range(of: Data("firstRangeBody".utf8)))
        XCTAssertNotNil(archive.range(of: Data("oneMiB".utf8)))

        // A reconnect retires pending device edits even on the same login.
        // Keep playback observations and the diagnostic share.
        let visit = app.account.accountFence()
        XCTAssertTrue(visit())
        runtime.publish(.connecting(server: phone.initial.server))
        XCTAssertFalse(visit())
        runtime.publish(.ready(initialLogin))
        XCTAssertFalse(visit())
        XCTAssertTrue(app.account.accountFence()())
        XCTAssertEqual(log.snapshot().counts.playback, 2)
        XCTAssertEqual(app.account.diagnosticsExport, share)
        XCTAssertTrue(FileManager.default.fileExists(atPath: share.url.path))

        app.account.open(.devices)
        let replacement = phone.replacement()
        phone.deviceGrant = replacement
        runtime.publish(.ready(identity(replacement)))
        delayed.finish(.failed)
        XCTAssertTrue(app.account.path.isEmpty)
        XCTAssertNil(app.account.diagnosticsExport)
        XCTAssertFalse(FileManager.default.fileExists(atPath: share.url.path))
        XCTAssertEqual(log.snapshot().counts.playback, 0)
        let pending = try XCTUnwrap(probes.begin(.artworkFetch))
        let current = try XCTUnwrap(probes.begin(.playerReady, engine: .primary))
        current.finish()
        runtime.emit(.exportDiagnostics)
        log.record(.playbackFailed)
        await app.account.exportDiagnostics()
        let nextShare = try XCTUnwrap(app.account.diagnosticsExport)
        let nextArchive = try Data(contentsOf: nextShare.url)
        XCTAssertNotNil(nextArchive.range(of: Data("playerReady".utf8)))
        for old in ["firstRangeBody", "oneMiB", "ticket"] {
            XCTAssertNil(nextArchive.range(of: Data(old.utf8)), old)
        }
        app.account.finishShare(share)
        XCTAssertEqual(app.account.diagnosticsExport, nextShare)
        let other = phone.replacement(account: UUID())
        phone.deviceGrant = other
        runtime.publish(.ready(identity(other)))
        pending.finish()
        XCTAssertFalse(FileManager.default.fileExists(atPath: nextShare.url.path))
        XCTAssertNil(app.integrations.panel)
        XCTAssertNil(app.account.diagnosticsExport)
        XCTAssertFalse(FileManager.default.fileExists(atPath: share.url.path))
        XCTAssertEqual(log.snapshot().counts.playback, 0)

        let link = "ferrex://tv-authorize?version=1&server_id=\(other.serverID.deviceWireID)&code=1234ABCD"
        app.links.receive(link)
        guard case .tv(let review) = app.integrations.panel else { return XCTFail("Expected TV prefill") }
        XCTAssertEqual(review.suggestedCode?.value, "1234ABCD")
        XCTAssertEqual(phone.approvalRequests, 0)
        let ending = try XCTUnwrap(probes.begin(.artworkResolve))
        phone.deviceGrant = nil
        runtime.publish(.signedOut(server: other.server, reason: .signedOut))
        ending.finish()
        XCTAssertEqual(log.snapshot().counts.playback, 0)
        XCTAssertNil(app.integrations.panel)
        XCTAssertNil(review.suggestedCode)
        XCTAssertEqual(review.step, .closed)

        runtime.publish(.ready(identity(other, scope: .playback)))
        XCTAssertFalse(app.account.canOpenPINSetup)
        XCTAssertFalse(app.account.canOpenTVAuthorization)
        app.account.openPINSetupFlow()
        app.account.openTVAuthorizationFlow()
        app.links.receive(link)
        XCTAssertNil(app.integrations.panel)
        XCTAssertEqual(app.links.notice, .needsPassword)
        XCTAssertEqual(phone.approvalRequests, 0)
        XCTAssertEqual(runtime.calls, [.start])
    }
}
