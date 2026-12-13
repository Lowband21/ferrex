import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class SettingsDiagnosticsTests: XCTestCase {
    /// The panel reducer keeps Android's transitions: export and clear report
    /// running, success and failure; clear asks first; dismiss resets both.
    func testPanelReducerFollowsAndroidTransitions() {
        var state = DiagnosticsPanelState()
        XCTAssertFalse(state.isBusy)
        state = state.reduced(.exportStarted)
        XCTAssertEqual(state.exportStatus, .running)
        XCTAssertTrue(state.isBusy)
        state = state.reduced(.exportSucceeded(fileName: "ferrex-diagnostics.zip"))
        XCTAssertEqual(state.exportStatus, .succeeded("The redacted diagnostics archive is ready to share."))
        state = state.reduced(.exportFailed(""))
        XCTAssertEqual(state.exportStatus, .failed("Diagnostics export failed. Retry or go back."))

        state = state.reduced(.clearRequested)
        XCTAssertTrue(state.clearConfirmationVisible)
        state = state.reduced(.clearCancelled)
        XCTAssertFalse(state.clearConfirmationVisible)
        state = state.reduced(.clearRequested).reduced(.clearStarted)
        XCTAssertFalse(state.clearConfirmationVisible)
        XCTAssertEqual(state.clearStatus, .running)
        state = state.reduced(.clearFailed("Disk full."))
        XCTAssertEqual(state.clearStatus, .failed("Diagnostics clear failed. Retry or go back."))
        state = state.reduced(.clearSucceeded)
        guard case .succeeded(let message) = state.clearStatus else { return XCTFail("Clear did not succeed") }
        XCTAssertTrue(message.contains("were kept"))
        state = state.reduced(.dismissMessages)
        XCTAssertEqual(state.exportStatus, .idle)
        XCTAssertEqual(state.clearStatus, .idle)
    }

    /// Summaries never render a token, account key, device identifier or
    /// route: only fixed categories, release information, phases and counts.
    @MainActor
    func testSummaryRowsRenderNoIdentifiers() throws {
        let view = try settingsReadyConnectionView()
        let device = UUID()
        let deviceSession = UUID()
        let state = try settingsReadyState(view, account: "account-7d3f-secret", server: "https://media.example:8443",
                                           deviceID: device, deviceSessionID: deviceSession)
        let rows = DiagnosticsSummaryPresenter.rows(
            build: AppBuildInfo(version: "0.47.0", build: "360"),
            device: SettingsDeviceSummary(model: "iPhone", system: "iOS 26.2", hardware: "iPhone13,2"),
            state: state, connection: view,
            recorded: DiagnosticsRecordedSummary(playbackEvents: 4, warnings: 1, errors: 2, retainedCrashes: 1))
        let values = Dictionary(uniqueKeysWithValues: rows.map { ($0.label, $0.value) })
        XCTAssertEqual(rows.map(\.label), ["App/build", "Device", "Server", "Session", "Connection", "Playback",
                                           "Crash signals", "Privacy"])
        XCTAssertEqual(values["App/build"], "Ferrex • v0.47.0 • build 360")
        XCTAssertEqual(values["Device"], "iPhone • iOS 26")
        XCTAssertEqual(values["Server"], "Configured")
        XCTAssertEqual(values["Session"], "Signed in with verified access")
        XCTAssertEqual(values["Connection"], "Connected")
        XCTAssertEqual(values["Playback"], "4 retained event(s) • 1 warning(s) • 2 error(s)")
        guard case .ready(let identity) = state else { return XCTFail("Not ready") }
        let rendered = rows.map(\.value).joined(separator: "\n")
        for secret in ["account-7d3f-secret", device.uuidString, device.uuidString.lowercased(),
                       deviceSession.uuidString, deviceSession.uuidString.lowercased(), "https://",
                       "media.example", "8443", identity.access.accountId, identity.access.serverId] {
            XCTAssertFalse(rendered.contains(secret), secret)
        }

        let unwired = DiagnosticsSummaryPresenter.rows(
            build: AppBuildInfo(version: nil, build: nil), device: SettingsDeviceSummary(model: "iPhone", system: "iOS"),
            state: nil, connection: nil, recorded: nil)
        let unwiredValues = Dictionary(uniqueKeysWithValues: unwired.map { ($0.label, $0.value) })
        XCTAssertEqual(unwiredValues["App/build"], "Ferrex • version not set in this build")
        XCTAssertEqual(unwiredValues["Server"], "Sign-in is not connected in this build")
        XCTAssertEqual(unwiredValues["Playback"], "Not recorded in this build")
        XCTAssertEqual(unwiredValues["Crash signals"], "Not recorded in this build")
    }

    /// Without a recorder export and clear stay off and
    /// nothing changes; with one, both run through it and report the outcome.
    @MainActor
    func testExportAndClearGoThroughTheRecorder() async {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let unavailable = AccountSettingsModel(dependencies: AccountSettingsDependencies(preferences: store))
        await unavailable.exportDiagnostics()
        unavailable.requestClearDiagnostics()
        await unavailable.confirmClearDiagnostics()
        XCTAssertEqual(unavailable.diagnosticsPanel, DiagnosticsPanelState())
        XCTAssertNil(unavailable.diagnosticsExport)
        await unavailable.refreshDiagnostics()
        XCTAssertNil(unavailable.diagnosticsRecorded)

        let recorder = SettingsFakeDiagnostics()
        let model = AccountSettingsModel(dependencies: AccountSettingsDependencies(preferences: store, diagnostics: recorder))
        await model.exportDiagnostics()
        XCTAssertEqual(model.diagnosticsExport?.url.lastPathComponent, "ferrex-diagnostics.zip")
        XCTAssertEqual(model.diagnosticsPanel.exportStatus,
                       .succeeded("The redacted diagnostics archive is ready to share."))
        XCTAssertEqual(model.diagnosticsRecorded, recorder.recorded)

        recorder.exportAnswer = .failure(.failed)
        model.diagnosticsExport = nil
        await model.exportDiagnostics()
        XCTAssertNil(model.diagnosticsExport)
        XCTAssertEqual(model.diagnosticsPanel.exportStatus, .failed("Diagnostics export failed. Retry or go back."))

        model.requestClearDiagnostics()
        XCTAssertTrue(model.diagnosticsPanel.clearConfirmationVisible)
        XCTAssertEqual(recorder.clears, 0)
        await model.confirmClearDiagnostics()
        XCTAssertEqual(recorder.clears, 1)
        XCTAssertFalse(model.diagnosticsPanel.clearConfirmationVisible)
        recorder.clearFails = true
        await model.confirmClearDiagnostics()
        XCTAssertEqual(recorder.clears, 1, "A clear without its confirmation does nothing")
        model.requestClearDiagnostics()
        await model.confirmClearDiagnostics()
        XCTAssertEqual(model.diagnosticsPanel.clearStatus, .failed("Diagnostics clear failed. Retry or go back."))
    }

    @MainActor
    func testClearConfirmationSurvivesAlertDismissalButCannotClearANewSession() async throws {
        let source = SettingsFakeDiagnostics()
        let model = AccountSettingsModel(dependencies: .init(diagnostics: source))
        model.requestClearDiagnostics()
        let clear = try XCTUnwrap(model.beginClearingDiagnostics())
        model.isConfirmingDiagnosticsClear = false
        XCTAssertNil(model.beginClearingDiagnostics())
        await clear.value
        XCTAssertEqual(source.clears, 1)

        model.requestClearDiagnostics()
        let stale = try XCTUnwrap(model.beginClearingDiagnostics())
        model.closeDiagnostics()
        await stale.value
        XCTAssertEqual(source.clears, 1)
        XCTAssertEqual(model.diagnosticsPanel, DiagnosticsPanelState())
    }

    @MainActor
    func testUntrustedLabelsAndMessagesCannotReachDiagnosticsUI() async throws {
        let secret = "Bearer fixture • https://10.2.3.4/secret • user@example.com • private media"
        let original = try settingsReadyConnectionView()
        let view = SessionFixtures.view(original.state, short: secret, detail: secret)
        let state = try settingsReadyState(view, account: secret, server: "https://10.2.3.4:8443/private")
        let rows = DiagnosticsSummaryPresenter.rows(
            build: .init(displayName: secret, version: "10.2.3.4", build: secret),
            device: .init(model: secret, system: secret, hardware: secret), state: state, connection: view, recorded: nil)
        let output = rows.map(\.value).joined(separator: "\n")
        for text in ["10.2.3.4", "8443", "Bearer", "https://", "user@example.com", "private media", "secret"] {
            XCTAssertFalse(output.contains(text))
        }
        var panel = DiagnosticsPanelState()
        for event in [DiagnosticsPanelEvent.exportSucceeded(fileName: secret), .exportFailed(secret), .clearFailed(secret)] {
            panel = panel.reduced(event)
            XCTAssertFalse(String(reflecting: panel).contains(secret))
        }
    }

    @MainActor
    func testShareRefusesNonlocalOrUnexpectedOutputAndDoesNotPrintFileDetails() async throws {
        let source = SettingsFakeDiagnostics()
        let model = AccountSettingsModel(dependencies: .init(diagnostics: source))
        let filename = NativeDiagnosticExports.fileName
        let invalid = try [
            XCTUnwrap(URL(string: "https://router.local/" + filename)),
            XCTUnwrap(URL(string: "file://router.local/tmp/" + filename)),
            XCTUnwrap(URL(string: "file:///tmp/" + filename + "?account=fixture")),
            XCTUnwrap(URL(string: "file:///tmp/" + filename + "#private")),
            URL(fileURLWithPath: "/tmp/Private Library.zip"),
            URL(fileURLWithPath: "/tmp/" + filename, isDirectory: true),
        ]
        for file in invalid {
            source.exportAnswer = .success(file)
            await model.exportDiagnostics()
            XCTAssertNil(model.diagnosticsExport)
            XCTAssertEqual(model.diagnosticsPanel.exportStatus, .failed("Diagnostics export failed. Retry or go back."))
        }
        XCTAssertTrue(source.discarded == invalid)
        let file = URL(fileURLWithPath: "/tmp/Private Library/" + filename)
        source.exportAnswer = .success(file)
        await model.exportDiagnostics()
        let bundle = try XCTUnwrap(model.diagnosticsExport)
        XCTAssertTrue(bundle.url == file)
        var log = ""
        dump([bundle], to: &log)
        dump([DiagnosticsPanelEvent.exportFailed("https://router.local/Private")], to: &log)
        XCTAssertFalse(log.contains("Private"))
        XCTAssertFalse(log.contains("router.local"))
        XCTAssertFalse(log.contains("file:"))
    }

    @MainActor
    func testCrashDeliveryCannotRefillAClearedLogOrCrossLogin() async throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: base) }
        let source = PhoneDiagnostics(temporaryDirectory: base)
        let delivery = PhoneDiagnostics.crashReceiver(for: source.log)
        delivery(2)
        XCTAssertEqual(source.log.snapshot().counts.crashes, 2)
        try await source.clearDiagnostics()
        await Task.detached { delivery(3) }.value
        XCTAssertEqual(source.log.snapshot().counts.app, 0)

        let beforeLogin = PhoneDiagnostics.crashReceiver(for: source.log)
        source.resetRecording()
        let current = PhoneDiagnostics.crashReceiver(for: source.log)
        await Task.detached {
            beforeLogin(4)
            current(1)
        }.value
        XCTAssertEqual(source.log.snapshot().counts.crashes, 1)
        current(-1)
        XCTAssertEqual(source.log.snapshot().counts.crashes, 1)
        current(Int.max)
        XCTAssertEqual(source.log.snapshot().counts.crashes, 500)
    }

    @MainActor
    func testCancellingAQueuedClearLeavesTheRecordingAndShareAlone() async throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: base) }
        let source = PhoneDiagnostics(temporaryDirectory: base)
        let model = AccountSettingsModel(dependencies: .init(diagnostics: source))
        source.log.record(.playbackPlaying)
        await model.exportDiagnostics()
        let file = try XCTUnwrap(model.diagnosticsExport)
        model.requestClearDiagnostics()
        let clear = try XCTUnwrap(model.beginClearingDiagnostics())
        clear.cancel()
        await clear.value
        XCTAssertFalse(model.diagnosticsPanel.isBusy)
        XCTAssertFalse(model.isConfirmingDiagnosticsClear)
        XCTAssertEqual(source.log.snapshot().counts.playback, 1)
        XCTAssertEqual(model.diagnosticsExport, file)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.url.path))
        model.requestClearDiagnostics()
        await model.confirmClearDiagnostics()
        XCTAssertEqual(source.log.snapshot().counts.playback, 0)
        XCTAssertNil(model.diagnosticsExport)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.url.path))
    }

    @MainActor
    func testClosingOrCancellingBeforeTheSnapshotCannotShareTheNextLogin() async throws {
        let source = SettingsFakeDiagnostics()
        let model = AccountSettingsModel(dependencies: .init(diagnostics: source))
        let old = try XCTUnwrap(model.beginExportDiagnostics())
        XCTAssertTrue(model.diagnosticsPanel.isBusy)
        XCTAssertNil(model.beginExportDiagnostics())
        model.closeDiagnostics()
        let next = try XCTUnwrap(model.beginExportDiagnostics())
        await old.value
        await next.value
        XCTAssertEqual(source.exports, 1)
        XCTAssertNotNil(model.diagnosticsExport)
        model.closeDiagnostics()

        let cancelled = try XCTUnwrap(model.beginExportDiagnostics())
        cancelled.cancel()
        await cancelled.value
        XCTAssertEqual(source.exports, 1)
        XCTAssertNil(model.diagnosticsExport)
        XCTAssertEqual(model.diagnosticsPanel, DiagnosticsPanelState())
        model.requestClearDiagnostics()
        XCTAssertNil(model.beginExportDiagnostics())
    }

    @MainActor
    func testLeavingDuringExportFencesTheCompletionAndDiscardsTheFile() async throws {
        let (store, suite) = makeSettingsStore()
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let source = SettingsFakeDiagnostics()
        source.delay = true
        let model = AccountSettingsModel(dependencies: .init(preferences: store, diagnostics: source))
        let export = Task { await model.exportDiagnostics() }
        for _ in 0..<200 where source.gate == nil { await Task.yield() }
        XCTAssertTrue(model.diagnosticsPanel.isBusy)
        model.closeDiagnostics()
        source.gate?.resume()
        await export.value
        XCTAssertEqual(source.discarded, [try source.exportAnswer.get()])
        XCTAssertNil(model.diagnosticsExport)
        XCTAssertNil(model.diagnosticsRecorded)
        XCTAssertFalse(model.diagnosticsPanel.isBusy)
    }

    @MainActor
    func testLiveSourceSharesOnlyOneProtectedArchiveAndClearsItsOwnHistory() async throws {
        let (store, suite) = makeSettingsStore()
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer {
            UserDefaults.standard.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: base)
        }
        let source = PhoneDiagnostics(temporaryDirectory: base)
        let model = AccountSettingsModel(dependencies: .init(preferences: store, diagnostics: source))
        source.log.record(.playbackBuffering)
        await model.refreshDiagnostics()
        XCTAssertEqual(model.diagnosticsRecorded?.warnings, 1)
        await model.exportDiagnostics()
        let archive = try XCTUnwrap(model.diagnosticsExport)
        XCTAssertTrue(FileManager.default.fileExists(atPath: archive.url.path))
        #if os(iOS) && !targetEnvironment(simulator)
        let attributes = try FileManager.default.attributesOfItem(atPath: archive.url.path)
        XCTAssertEqual(attributes[.protectionKey] as? FileProtectionType, .complete)
        #endif
        // A swipe can clear SwiftUI's item before UIKit calls the old
        // completion handler. Never advertise an already discarded file.
        model.diagnosticsExport = nil
        XCTAssertEqual(model.diagnosticsPanel.exportStatus, .idle)
        XCTAssertFalse(FileManager.default.fileExists(atPath: archive.url.path))
        await model.exportDiagnostics()
        let second = try XCTUnwrap(model.diagnosticsExport)
        let status = model.diagnosticsPanel.exportStatus
        model.finishShare(archive)
        XCTAssertEqual(model.diagnosticsPanel.exportStatus, status)
        XCTAssertEqual(model.diagnosticsExport, second)
        model.closeDiagnostics()
        XCTAssertFalse(FileManager.default.fileExists(atPath: second.url.path))
        model.requestClearDiagnostics()
        await model.confirmClearDiagnostics()
        XCTAssertEqual(source.log.snapshot().counts.playback, 0)
    }
}
