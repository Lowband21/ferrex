import SwiftUI
import FerrexPresentationCore

/// The Account destination: the hub and the page stack above it.
public struct AccountSettingsView: View {
    @Bindable private var model: AccountSettingsModel

    public init(model: AccountSettingsModel) {
        self.model = model
    }

    public var body: some View {
        NavigationStack(path: $model.path) {
            AccountHubView(model: model)
                .navigationDestination(for: SettingsRoute.self) { route in
                    SettingsRouteView(model: model, route: route)
                }
        }
        .id(model.accountBinding)
        .task(id: model.accountBinding) { await model.bindCurrentAccount() }
        .alert(model.confirmation?.title ?? "", isPresented: $model.isConfirming, presenting: model.confirmation) { confirmation in
            Button(confirmation.confirmLabel, role: .destructive) { model.confirm(confirmation) }
            Button("Cancel", role: .cancel) { model.cancelConfirmation() }
        } message: { confirmation in
            Text(confirmation.message)
        }
    }
}

/// Android `PhoneAccountWorkspace`'s "account" route.
struct AccountHubView: View {
    let model: AccountSettingsModel

    var body: some View {
        List {
            AccountHubHeader(title: model.title, server: model.serverLabel, status: model.statusText)
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
            if model.overviewRefreshFailed {
                Button { Task { await model.loadOverview() } } label: {
                    SettingsRowLabel(title: "Could not refresh your account",
                                     detail: "Showing what loaded before. Tap to try again.",
                                     symbol: "arrow.clockwise", tint: SettingsPalette.error)
                }
                .settingsRow()
            }
            Section {
                if model.canManageAccount {
                    hubLink(.profile)
                    hubLink(.devices)
                    hubLink(.sessions)
                    if model.canOpenPINSetup {
                        Button { model.openPINSetupFlow() } label: {
                            SettingsRowLabel(title: "PIN & device trust", detail: "Set up PIN sign-in on this phone", symbol: "lock.shield")
                        }
                        .settingsRow()
                    }
                    if model.canOpenTVAuthorization {
                        Button { model.openTVAuthorizationFlow() } label: {
                            SettingsRowLabel(title: "Sign in to a TV", detail: "Approve a TV on this account", symbol: "tv")
                        }
                        .settingsRow()
                    }
                }
                hubLink(.appAndConnection)
            } header: {
                SettingsSectionHeader("Account")
            }
            if model.showsServer || !model.administrationPages.isEmpty {
                Section {
                    if model.showsServer { serverLink }
                    ForEach(model.administrationPages, id: \.self) { page in
                        hubLink(.administration(page))
                    }
                } header: {
                    SettingsSectionHeader("Administration")
                }
            }
            if let signOut = model.signOutAction {
                Section {
                    SettingsActionRow(action: signOut, symbol: "rectangle.portrait.and.arrow.right",
                                      destructive: true) { model.request(.signOut) }
                }
            }
        }
        .settingsList()
        .refreshable { await model.loadOverview() }
        .settingsPage("Account")
    }

    private var serverLink: some View {
        let calls = model.server?.calls ?? 0
        return NavigationLink(value: SettingsRoute.server) {
            HStack(spacing: 8) {
                SettingsRowLabel(title: SettingsRoute.server.settingsTitle,
                                 detail: calls > 0 ? ServerWords.needsYou(calls) : model.permissions.map(ServerWords.page),
                                 symbol: SettingsRoute.server.settingsSymbol)
                ServerSign(calls: calls)
            }
        }
        .settingsRow()
    }

    private func hubLink(_ route: SettingsRoute) -> some View {
        NavigationLink(value: route) {
            SettingsRowLabel(title: route.settingsTitle, detail: route.settingsDetail, symbol: route.settingsSymbol)
        }
        .settingsRow()
    }
}

struct AccountHubHeader: View {
    let title: String
    let server: String?
    let status: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(.title2.weight(.semibold))
                .foregroundStyle(SettingsPalette.text)
                .accessibilityAddTraits(.isHeader)
            if let server {
                Label(server, systemImage: "server.rack")
                    .font(.subheadline)
                    .foregroundStyle(SettingsPalette.muted)
            }
            if let status {
                SettingsNote(status)
            }
        }
        .padding(.vertical, 8)
        .accessibilityElement(children: .combine)
    }
}

/// One of the shared lifecycle's recovery actions: its label, detail and
/// availability are Rust's; a disabled action shows why instead of its label.
struct SettingsActionRow: View {
    let action: ConnectionAction
    let symbol: String
    var destructive = false
    let perform: @MainActor () -> Void

    var body: some View {
        Button { perform() } label: {
            SettingsRowLabel(title: title, detail: action.detail.en, symbol: symbol,
                             tint: destructive ? SettingsPalette.error : SettingsPalette.accent,
                             titleColor: destructive ? SettingsPalette.error : SettingsPalette.text)
        }
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.55)
        .settingsRow()
    }

    private var enabled: Bool { action.availability == .enabled }

    private var title: String {
        if case .disabled(let reason) = action.availability { return reason.en }
        return action.label.en
    }
}

/// The page for one route.
struct SettingsRouteView: View {
    let model: AccountSettingsModel
    let route: SettingsRoute

    var body: some View {
        switch route {
        case .appAndConnection:
            AppConnectionSettingsView(model: model)
        case .diagnostics:
            SettingsDiagnosticsView(model: model)
        case .about:
            SettingsAboutView(model: model)
        case .notice(let id):
            if let notice = model.notice(id: id) {
                SettingsNoticeView(notice: notice)
            } else {
                SettingsUnavailableView(title: route.settingsTitle, symbol: route.settingsSymbol)
            }
        case .profile:
            if model.canManageAccount, let source = model.profileSource {
                AccountProfileView(model: model, source: source)
            } else {
                unavailable
            }
        case .devices:
            if model.canManageAccount, let source = model.devicesSource {
                AccountDevicesView(model: model, source: source)
            } else {
                unavailable
            }
        case .sessions:
            if model.canManageAccount, let source = model.signInsSource {
                AccountSignInsView(model: model, source: source)
            } else {
                unavailable
            }
        case .server:
            if model.showsServer, let watch = model.server, let rights = model.permissions {
                ServerPageView(watch: watch, rights: rights, address: model.session?.state.server)
            } else {
                unavailable
            }
        case .administration(let page):
            if model.administrationPages.contains(page), let source = model.administrationSource,
               page != .security || source is LiveFeatureData {
                AdministrationListView(model: model, page: page, source: source)
            } else {
                unavailable
            }
        }
    }

    /// Seam U4: a server-backed page without a source in this build.
    private var unavailable: some View {
        SettingsUnavailableView(title: route.settingsTitle, symbol: route.settingsSymbol, detail: route.settingsDetail)
    }
}

extension ConnectionActionKind {
    /// The SF Symbol for a recovery action in settings.
    var settingsSymbol: String {
        switch self {
        case .retry: "arrow.clockwise"
        case .signOut: "rectangle.portrait.and.arrow.right"
        case .changeServer: "server.rack"
        case .resetConnection: "xmark.circle"
        case .diagnostics: "stethoscope"
        case .clearCache: "trash"
        case .quit: "power"
        }
    }
}
