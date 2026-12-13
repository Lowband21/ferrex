import SwiftUI

/// The Account destination root: the account hub, App & connection,
/// diagnostics and about, including the VLCKit LGPL notices.
///
/// The composition (`ClientAppModel`) injects one `AccountSettingsModel` with
/// `.environment(model)`, built from `AccountSettingsDependencies` (the session
/// through `SessionAccountSettingsSession`, so its actions are the session model's).
/// Without one, this shows the device-local settings and says sign-in is not
/// connected; it never starts a session, so launch stays inert in the test host.
///
/// The product model reads profile, device and session data from the live
/// feature service. The diagnostics and TV approval sources are separate.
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
