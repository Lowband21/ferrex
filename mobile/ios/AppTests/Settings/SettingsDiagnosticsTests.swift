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
        XCTAssertEqual(state.exportStatus, .succeeded("Export ready: ferrex-diagnostics.zip. Choose where to send it."))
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
        XCTAssertEqual(state.clearStatus, .failed("Disk full."))
        state = state.reduced(.clearSucceeded)
        guard case .succeeded(let message) = state.clearStatus else { return XCTFail("Clear did not succeed") }
        XCTAssertTrue(message.contains("were kept"))
        state = state.reduced(.dismissMessages)
        XCTAssertEqual(state.exportStatus, .idle)
        XCTAssertEqual(state.clearStatus, .idle)
    }

    /// Summaries never render a token, account key, device identifier or
    /// route: only the server's host, phases and counts.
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
                                           "Retained crashes", "Privacy"])
        XCTAssertEqual(values["App/build"], "Ferrex • v0.47.0 • build 360")
        XCTAssertEqual(values["Device"], "iPhone • iOS 26.2 • iPhone13,2")
        XCTAssertEqual(values["Server"], "media.example:8443")
        XCTAssertEqual(values["Session"], "Signed in; access verified")
        XCTAssertEqual(values["Connection"], view.status.short)
        XCTAssertEqual(values["Playback"], "4 retained event(s) • 1 warning(s) • 2 error(s)")
        guard case .ready(let identity) = state else { return XCTFail("Not ready") }
        let rendered = rows.map(\.value).joined(separator: "\n")
        for secret in ["account-7d3f-secret", device.uuidString, device.uuidString.lowercased(),
                       deviceSession.uuidString, deviceSession.uuidString.lowercased(), "https://",
                       identity.access.accountId, identity.access.serverId] {
            XCTAssertFalse(rendered.contains(secret), secret)
        }

        let unwired = DiagnosticsSummaryPresenter.rows(
            build: AppBuildInfo(version: nil, build: nil), device: SettingsDeviceSummary(model: "iPhone", system: "iOS"),
            state: nil, connection: nil, recorded: nil)
        let unwiredValues = Dictionary(uniqueKeysWithValues: unwired.map { ($0.label, $0.value) })
        XCTAssertEqual(unwiredValues["App/build"], "Ferrex • version not set in this build")
        XCTAssertEqual(unwiredValues["Server"], "Sign-in is not connected in this build")
        XCTAssertEqual(unwiredValues["Playback"], "Not recorded in this build")
        XCTAssertEqual(unwiredValues["Retained crashes"], "Not recorded in this build")
    }

    /// Without the redacting recorder (U23) export and clear stay off and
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
                       .succeeded("Export ready: ferrex-diagnostics.zip. Choose where to send it."))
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
}
