import SwiftUI
import FerrexDesign
import FerrexFoundation

private extension View {
    func accountFeedback(_ notice: AccountPageNotice?, mustSignIn: Bool = false,
                         signIn: (@MainActor () -> Void)? = nil) -> some View {
        let action = mustSignIn ? signIn.map { FerrexStatusAction("Sign in again", perform: $0) } : nil
        return ferrexFeedback(notice.map { report in
            let kind: FerrexFeedback.Kind = switch report.kind {
            case .confirmation: .toast
            case .unavailable: .warningToast
            case .failedAction: .alert
            }
            return FerrexFeedback(report.message, kind: kind, action: action)
        } ?? action.map { FerrexFeedback("Sign in again", kind: .warningToast, action: $0) })
    }
}

struct AccountProfileView: View {
    let model: AccountSettingsModel
    @State private var page: AccountProfilePage

    init(model: AccountSettingsModel, source: any AccountProfileSource) {
        self.model = model
        _page = State(initialValue: AccountProfilePage(source: source, isCurrent: model.accountFence()))
    }

    var body: some View {
        @Bindable var binding = page
        List {
            if let profile = page.profile {
                Section {
                    Text("@\(profile.username)")
                        .font(.body)
                        .foregroundStyle(SettingsPalette.muted)
                        .settingsRow()
                    if profile.requiresPinSetup {
                        SettingsNote("Password sign-in is active. PIN sign-in is not set up for this device.").settingsRow()
                    }
                    TextField("Display name", text: $binding.displayName)
                        .textContentType(.name)
                        .foregroundStyle(SettingsPalette.text)
                        .disabled(page.busy || page.mustSignIn)
                        .settingsRow()
                } header: {
                    SettingsSectionHeader("Profile")
                }
                Section {
                    SettingsNote("Leave these empty to keep your current password. A password change signs out your sessions.")
                        .settingsRow()
                    SecureField("Current password", text: $binding.currentPassword)
                        .textContentType(.password)
                        .settingsRow()
                    SecureField("New password", text: $binding.newPassword)
                        .textContentType(.newPassword)
                        .settingsRow()
                    VStack(alignment: .leading, spacing: 0) {
                        SecureField("Confirm new password", text: $binding.confirmPassword)
                            .textContentType(.newPassword)
                        FerrexFieldGuidance(page.passwordsDiffer ? "The new passwords do not match." : nil)
                    }
                    .settingsRow()
                } header: {
                    SettingsSectionHeader("Change password")
                }
                .disabled(page.busy || page.mustSignIn)
                Section {
                    Button { Task { await page.save() } } label: {
                        SettingsRowLabel(title: page.busy ? "Saving…" : "Save profile", symbol: "checkmark")
                    }
                    .disabled(!page.canSave)
                    .opacity(page.canSave ? 1 : 0.55)
                    .settingsRow()
                }
            } else {
                AccountPageLoadRow(state: page.state)
            }
        }
        .settingsList()
        .accountFeedback(page.notice, mustSignIn: page.mustSignIn) { model.signInAgain() }
        .task { await page.loadIfNeeded() }
        .refreshable { await page.reload() }
        .onServerReturn { if page.state == .failed { Task { await page.reload() } } }
        .settingsPage(SettingsRoute.profile.settingsTitle)
    }
}

/// Android's "devices" route.
struct AccountDevicesView: View {
    let model: AccountSettingsModel
    @State private var page: AccountDevicesPage

    init(model: AccountSettingsModel, source: any AccountDevicesSource) {
        self.model = model
        _page = State(initialValue: AccountDevicesPage(source: source, currentDeviceSessionID: model.deviceSessionID,
                                                       isCurrent: model.accountFence()))
    }

    var body: some View {
        @Bindable var binding = page
        List {
            if !page.mustSignIn && page.state == .loaded && page.rows.isEmpty {
                SettingsNote("No registered devices.").settingsRow()
            } else if page.rows.isEmpty {
                AccountPageLoadRow(state: page.state)
            }
            ForEach(page.rows) { row in
                Section {
                    AccountDeviceSummary(row: row)
                        .settingsRow()
                    AccountDeviceRename(row: row, enabled: page.state == .loaded && !page.busy && !page.mustSignIn) { name in
                        Task { await page.rename(row, to: name) }
                    }
                    .settingsRow()
                    if !row.device.revoked {
                        Button { page.requestRemoval(of: row, action: .revoke) } label: {
                            SettingsRowLabel(title: "Revoke access", symbol: "xmark.circle")
                        }
                        .disabled(page.state != .loaded || page.busy || page.mustSignIn)
                        .settingsRow()
                        if row.device.remembered {
                            Button { page.requestRemoval(of: row, action: .forgetTrust) } label: {
                                SettingsRowLabel(title: "Forget trust", symbol: "hand.raised.slash")
                            }
                            .disabled(page.state != .loaded || page.busy || page.mustSignIn)
                            .settingsRow()
                        }
                    }
                    Button(role: .destructive) { page.requestRemoval(of: row, action: .remove) } label: {
                        SettingsRowLabel(title: "Remove device", symbol: "trash",
                                         tint: SettingsPalette.error, titleColor: SettingsPalette.error)
                    }
                    .disabled(page.state != .loaded || page.busy || page.mustSignIn)
                    .settingsRow()
                }
            }
        }
        .settingsList()
        .accountFeedback(page.notice, mustSignIn: page.mustSignIn) { model.signInAgain() }
        .task { await page.loadIfNeeded() }
        .refreshable { await page.reload() }
        .onServerReturn { if page.state == .failed { Task { await page.reload() } } }
        .settingsPage(SettingsRoute.devices.settingsTitle)
        .alert(page.removal?.title ?? "", isPresented: $binding.isConfirmingRemoval, presenting: page.removal) { removal in
            Button(removal.action == .remove ? "Remove device" : "Confirm", role: .destructive) {
                Task { await page.confirm(removal) }
            }
            Button("Cancel", role: .cancel) {}
        } message: { removal in
            Text(removal.message)
        }
    }
}

struct AccountDeviceSummary: View {
    let row: AccountDeviceRow

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(row.title)
                .font(.headline)
                .foregroundStyle(SettingsPalette.text)
            if row.isCurrent {
                Text("This device")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(SettingsPalette.accent)
            }
            Text(row.detail)
                .font(.footnote)
                .foregroundStyle(SettingsPalette.muted)
            Text(row.activity.map { "\(row.activityLabel) \($0.formatted(date: .abbreviated, time: .shortened))" }
                 ?? row.activityLabel)
                .font(.footnote)
                .foregroundStyle(SettingsPalette.muted)
            Text(row.status)
                .font(.footnote)
                .foregroundStyle(SettingsPalette.muted)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}

/// A device's name field and its save action.
struct AccountDeviceRename: View {
    let row: AccountDeviceRow
    let enabled: Bool
    let save: @MainActor (String) -> Void
    @State private var name: String

    init(row: AccountDeviceRow, enabled: Bool, save: @escaping @MainActor (String) -> Void) {
        self.row = row
        self.enabled = enabled
        self.save = save
        _name = State(initialValue: row.displayName ?? "")
    }

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                TextField("Device name", text: $name)
                    .privacySensitive()
                    .foregroundStyle(SettingsPalette.text)
                    .submitLabel(.done)
                    .onSubmit { if enabled && changed { save(name) } }
                FerrexFieldGuidance(name != (row.displayName ?? "") && NativeClientIdentity.displayName(name) == nil
                                    ? SessionSignInProblem.invalidDeviceName.message : nil)
            }
            Button { save(name) } label: {
                Image(systemName: "checkmark.circle")
                    .font(.title3)
                    .foregroundStyle(SettingsPalette.accent)
            }
            .buttonStyle(.plain)
            .disabled(!enabled || !changed)
            .opacity(enabled && changed ? 1 : 0.4)
            .accessibilityLabel("Save name")
        }
        .disabled(!enabled)
        .onChange(of: row.displayName) { _, saved in name = saved ?? "" }
    }

    private var changed: Bool { row.replacementName(name) != nil }
}

/// Android's "sessions" route.
struct AccountSignInsView: View {
    @State private var page: AccountSignInsPage

    init(model: AccountSettingsModel, source: any AccountSignInsSource) {
        _page = State(initialValue: AccountSignInsPage(source: source, isCurrent: model.accountFence()))
    }

    var body: some View {
        @Bindable var binding = page
        List {
            SettingsNote("Active sign-ins for this account. Signing out the current session returns it to sign-in.")
                .settingsRow()
            if page.state == .loaded && page.signIns.isEmpty {
                SettingsNote("No active sessions.").settingsRow()
            } else if page.signIns.isEmpty {
                AccountPageLoadRow(state: page.state)
            }
            ForEach(page.signIns) { signIn in
                Section {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(signIn.deviceName ?? "Unnamed device")
                            .font(.headline)
                            .foregroundStyle(SettingsPalette.text)
                        Text("Last active \(signIn.lastActive.formatted(date: .abbreviated, time: .shortened))")
                            .font(.footnote)
                            .foregroundStyle(SettingsPalette.muted)
                        if let address = signIn.ipAddress {
                            Text(address)
                                .font(.footnote.monospaced())
                                .foregroundStyle(SettingsPalette.muted)
                        }
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                    .settingsRow()
                    Button { page.requestSignOut(signIn) } label: {
                        SettingsRowLabel(title: "Sign out session", symbol: "rectangle.portrait.and.arrow.right",
                                         tint: SettingsPalette.error, titleColor: SettingsPalette.error)
                    }
                    .disabled(page.busy)
                    .settingsRow()
                }
            }
        }
        .settingsList()
        .accountFeedback(page.notice)
        .task { await page.loadIfNeeded() }
        .refreshable { await page.reload() }
        .onServerReturn { if page.state == .failed { Task { await page.reload() } } }
        .settingsPage(SettingsRoute.sessions.settingsTitle)
        .alert("Sign out this session?", isPresented: $binding.isConfirmingSignOut, presenting: page.pendingSignOut) { signIn in
            Button("Sign out", role: .destructive) { Task { await page.confirmSignOut(signIn) } }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("This device will need to sign in again.")
        }
    }
}

/// The administration lists and their selected editors.
struct AdministrationListView: View {
    @State private var page: AdministrationListPage
    @State private var edit: ManagementForm?
    @State private var browser: CatalogBrowser?
    private let model: AccountSettingsModel
    private let source: LiveFeatureData?

    init(model: AccountSettingsModel, page administrationPage: AdministrationPage, source: any AdministrationSource) {
        self.model = model
        self.source = source as? LiveFeatureData
        _page = State(initialValue: AdministrationListPage(page: administrationPage, source: source,
                                                           isCurrent: model.accountFence()))
    }

    var body: some View {
        @Bindable var binding = page
        List {
            if source == nil { SettingsNote("Read-only in this build.").settingsRow() }
            switch page.page {
            case .users:
                if source != nil, page.state == .loaded, allows("users:create") {
                    Button("New account") { edit = page.editor(.user(nil)) }.settingsRow()
                }
                if page.state == .loaded && page.filteredUsers.isEmpty {
                    SettingsNote("No accounts found.").settingsRow()
                }
                ForEach(page.filteredUsers) { user in
                    Button { edit = page.editor(.user(user.id)) } label: {
                        SettingsRowLabel(title: AdministrationListPage.userTitle(user),
                                         detail: AdministrationListPage.userDetail(user), symbol: "person")
                    }
                    .disabled(source == nil)
                    .settingsRow()
                }
            case .roles:
                ForEach(page.roles) { role in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(role.name.prefix(1).uppercased() + role.name.dropFirst())
                            .font(.headline)
                            .foregroundStyle(SettingsPalette.text)
                        if let summary = role.summary {
                            Text(summary)
                                .font(.footnote)
                                .foregroundStyle(SettingsPalette.muted)
                        }
                        ForEach(role.permissions, id: \.self) { permission in
                            Text(AdministrationListPage.permissionLabel(permission))
                                .font(.footnote)
                                .foregroundStyle(SettingsPalette.text)
                        }
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                    .settingsRow()
                }
            case .libraries:
                if source != nil, page.state == .loaded, allows("libraries:create") {
                    Button("New library") { edit = page.editor(.library(nil)) }.settingsRow()
                }
                let listed = Set(page.libraries.map(\.id))
                let owned = page.state == .loaded ? browser?.managed.filter { !listed.contains($0.id) } ?? [] : []
                if page.state == .loaded && page.libraries.isEmpty && owned.isEmpty {
                    SettingsNote("No libraries yet.").settingsRow()
                }
                ForEach(page.libraries) { library in
                    Button { edit = page.editor(.library(library.id)) } label: {
                        SettingsRowLabel(title: library.name, detail: AdministrationListPage.libraryDetail(library),
                                         symbol: "books.vertical")
                    }
                    .disabled(source == nil)
                    .settingsRow()
                }
                ForEach(owned, id: \.id) { library in
                    Button {
                        edit = page.editor(.personalLibrary(library.id), browser: browser)
                    } label: {
                        SettingsRowLabel(title: library.name, detail: LibraryTypeChoice.personal.rawValue,
                                         symbol: "books.vertical")
                    }
                    .settingsRow()
                }
            case .security:
                Button("Password, PIN and device trust policies") { edit = page.editor(.security) }
                    .disabled(page.state != .loaded)
                    .settingsRow()
            }
            if page.state != .loaded {
                AccountPageLoadRow(state: page.state)
            }
        }
        .settingsList()
        .accountFeedback(page.notice)
        .task { await page.loadIfNeeded() }
        .refreshable { await page.reload() }
        .onServerReturn { if page.state == .failed { Task { await page.reload() } } }
        .task(id: source?.session?.generation) {
            guard page.page == .libraries else { return }
            browser?.close()
            let next = source?.libraryBrowser(permitted: model.accountFence())
            browser = next
            await next?.watch()
        }
        .onDisappear { browser?.close() }
        .settingsPage(page.page.settingsTitle)
        .modifier(AdministrationSearch(enabled: page.page == .users, query: $binding.query))
        .sheet(item: $edit, onDismiss: {
            browser?.deselect()
            let current = model.accountFence()
            Task {
                guard current() else { return }
                await model.loadOverview()
                if current(), model.administrationPages.contains(page.page) { await page.reload() }
            }
        }) { form in ManagementSheet(form: form, browser: browser) }
    }

    private func allows(_ key: String) -> Bool { model.permissions?.allows(key) == true }
}

/// User search, only on the Users page.
struct AdministrationSearch: ViewModifier {
    let enabled: Bool
    @Binding var query: String

    @ViewBuilder
    func body(content: Content) -> some View {
        if enabled {
            content.searchable(text: $query, prompt: "Find a user")
        } else {
            content
        }
    }
}

/// Loading and failure rows for a page that has nothing to show yet.
struct AccountPageLoadRow: View {
    let state: AccountPageLoad

    var body: some View {
        switch state {
        case .idle, .loading:
            ProgressView()
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityLabel("Loading")
                .settingsRow()
        case .failed:
            SettingsNote("Nothing to show. Pull to refresh.").settingsRow()
        case .loaded:
            EmptyView()
        }
    }
}
