import SwiftUI

/// The Account destination root: the account hub, App & connection,
/// diagnostics and about, including the VLCKit LGPL notices.
///
/// Integration injects one `AccountSettingsModel` with `.environment(model)`,
/// built from `AccountSettingsDependencies` (the session through
/// `NativeAccountSettingsSession`, since typed session state, U2, has landed).
/// Without one, this shows the device-local settings and says sign-in is not
/// connected; it never starts a session, so launch stays inert in the test host.
///
/// Open seams: server-backed account and administration data wait on the
/// account family's DTO decision (U4: `AccountServiceSource` and the page
/// sources in `AccountPageSources.swift`); diagnostics
/// export waits on the redacting logger (U23, `DiagnosticsSource`); TV
/// approval is its own slice (`openTVAuthorization`).
struct AccountRoot: View {
    @Environment(AccountSettingsModel.self) private var injected: AccountSettingsModel?

    var body: some View {
        if let injected {
            AccountSettingsView(model: injected)
        } else {
            StandaloneAccountSettings()
        }
    }
}

/// The Account destination before integration wires a model in.
private struct StandaloneAccountSettings: View {
    @State private var model: AccountSettingsModel

    init() {
        _model = State(initialValue: AccountSettingsModel())
    }

    var body: some View {
        AccountSettingsView(model: model)
    }
}
