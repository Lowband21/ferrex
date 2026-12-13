import SwiftUI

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
                statusBand(model.diagnosticsPanel.exportStatus)
                statusBand(model.diagnosticsPanel.clearStatus)
                if !model.diagnostics.isAvailable {
                    band(title: "Export unavailable",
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

    @ViewBuilder
    private func statusBand(_ status: DiagnosticsActionStatus) -> some View {
        switch status {
        case .idle:
            EmptyView()
        case .running:
            band(title: "Diagnostics action in progress", body: "Please wait. You can go back at any time.")
        case .succeeded(let message):
            band(title: "Diagnostics updated", body: message)
        case .failed(let message):
            band(title: "Diagnostics action failed", body: message, error: true)
        }
    }

    private func band(title: String, body: String, error: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(error ? SettingsPalette.error : SettingsPalette.accent)
            Text(body)
                .font(.footnote)
                .foregroundStyle(SettingsPalette.text)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .settingsRow()
    }
}
