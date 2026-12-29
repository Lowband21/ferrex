import SwiftUI
import FerrexDesign

/// Android `PhoneDiagnosticsScreen`: safe summaries, a redacted export and
/// clearing only diagnostics and logs.
struct SettingsDiagnosticsView: View {
    @Bindable var model: AccountSettingsModel

    var body: some View {
        List {
            Section {
                SettingsNote("Review private summaries, share a redacted ZIP or clear local diagnostics. "
                             + "Events stay in memory until you sign out, clear them or close the app.")
                    .settingsRow()
                if !model.diagnostics.isAvailable {
                    availability(title: "Export unavailable",
                         body: "This build does not record diagnostics yet, so there is nothing to export or clear. "
                             + "Recovery actions stay available.")
                }
            }
            Section {
                ForEach(model.diagnosticsRows(device: .current()), id: \.label) { row in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(row.label)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(SettingsPalette.accent)
                        Text(row.value)
                            .font(.footnote)
                            .foregroundStyle(SettingsPalette.text)
                            .textSelection(.enabled)
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                    .settingsRow()
                }
            } header: {
                SettingsSectionHeader("Summary")
            }
            if model.diagnostics.isAvailable {
                Section {
                    Button { model.beginExportDiagnostics() } label: {
                        SettingsRowLabel(title: model.diagnosticsPanel.exportStatus == .running
                                             ? "Preparing export…" : "Export diagnostics",
                                         detail: "Share a redacted bundle", symbol: "square.and.arrow.up")
                    }
                    .disabled(model.diagnosticsPanel.isBusy)
                    .settingsRow()
                    Button { model.requestClearDiagnostics() } label: {
                        SettingsRowLabel(title: model.diagnosticsPanel.clearStatus == .running
                                             ? "Clearing diagnostics…" : "Clear diagnostics",
                                         detail: "Events, crash counts and temporary exports",
                                         symbol: "trash", tint: SettingsPalette.error)
                    }
                    .disabled(model.diagnosticsPanel.isBusy)
                    .settingsRow()
                }
            }
        }
        .settingsList()
        .ferrexFeedback([model.diagnosticsPanel.exportStatus, model.diagnosticsPanel.clearStatus].compactMap(feedback))
        .task { await model.refreshDiagnostics() }
        .settingsPage(SettingsRoute.diagnostics.settingsTitle)
        .alert("Clear diagnostics?", isPresented: $model.isConfirmingDiagnosticsClear) {
            Button("Clear diagnostics", role: .destructive) { model.beginClearingDiagnostics() }
            Button("Cancel", role: .cancel) { model.cancelClearDiagnostics() }
        } message: {
            Text("This clears local events, crash counts and temporary exports. Sign-in, "
                 + "server, library data and playback state are kept.")
        }
        .sheet(item: $model.diagnosticsExport) { export in
            SettingsShareSheet(url: export.url) { model.finishShare(export) }
        }
        .onDisappear { if model.diagnosticsExport == nil { model.closeDiagnostics() } }
    }

    private func feedback(_ status: DiagnosticsActionStatus) -> FerrexFeedback? {
        switch status {
        case .idle, .running: nil
        case .succeeded(let message): FerrexFeedback("Diagnostics updated", message, kind: .toast)
        case .failed(let message): FerrexFeedback("Diagnostics action failed", message)
        }
    }

    private func availability(title: String, body: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(SettingsPalette.accent)
            Text(body)
                .font(.footnote)
                .foregroundStyle(SettingsPalette.text)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .settingsRow()
    }
}
