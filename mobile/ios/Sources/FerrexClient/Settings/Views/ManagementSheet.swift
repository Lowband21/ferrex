import SwiftUI
import FerrexConnectFfi
import FerrexPresentationFfi

/// Focused editor for a selected administration row. The original list and
/// account navigation remain owned by the existing settings pages.
struct ManagementSheet: View {
    let form: ManagementForm
    let browser: CatalogBrowser?
    @Environment(\.scenePhase) private var phase
    @State private var personal = false
    @State private var roots = [String]()
    private var busy: Bool { form.busy || ((personal || managing) && browser?.screen.busy == true) }
    private var managing: Bool {
        if case .personalLibrary = form.target { return true }
        return false
    }
    @State private var confirmation: ManagementAction?
    @State private var password = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                if form.session != form.source.session {
                    Text("The account or its access changed. Reopen settings.")
                } else {
                    if form.busy { ProgressView("Checking with the server…") }
                    if let message = form.message { Text(message) }
                    if form.ready && !form.finished {
                        switch form.target {
                        case .user: account
                        case .library: library
                        case .personalLibrary(let id):
                            if let browser, browser.selected?.id == id, browser.managed.contains(where: { $0.id == id }) {
                                PersonalLibrarySettings(browser: browser)
                            } else {
                                Text("The server could not confirm access to this library.")
                            }
                        case .security: security
                        }
                    }
                }
            }
            .disabled(busy)
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    if managing, let browser, case .sharing = browser.screen.visit.route {
                        Button("Back") {
                            let visit = browser.screen.visit
                            Task { await browser.act(.back, shown: visit) }
                        }.disabled(busy)
                    } else {
                        Button(managing || form.finished ? "Done" : "Cancel") { dismiss() }.disabled(busy)
                    }
                }
            }
            .confirmationDialog(confirmation?.title ?? "", isPresented: Binding(
                get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }
            ), titleVisibility: .visible, presenting: confirmation) { action in
                Button(action.title, role: action.destructive ? .destructive : nil) {
                    let value = password
                    password = ""
                    if case .saveLibrary = action, personal {
                        guard form.target == .library(nil), form.ready, !form.finished,
                              form.session == form.source.session, form.allows("libraries:create"),
                              let browser, browser.belongs(to: form.source), browser.canCreate, browser.screen.visit.route == .create else { return }
                        let visit = browser.screen.visit
                        let create = CatalogBrowser.Command.create(form.configuration.name, roots)
                        Task {
                            await browser.act(create, shown: visit)
                            if !browser.current || browser.screen.visit.route != .create { dismiss() }
                        }
                    } else {
                        Task { await form.perform(action, password: value) }
                    }
                }
            } message: { action in
                Text(summary(action))
            }
        }
        .privacySensitive(managing || personal)
        .overlay { if (managing || personal) && phase != .active { Color.black.ignoresSafeArea() } }
        .interactiveDismissDisabled(busy)
        .task { await form.load() }
        .onDisappear { password = "" }
    }

    private var title: String {
        switch form.target {
        case .user(nil): "New account"
        case .user: "Manage account"
        case .library(nil): "New library"
        case .library, .personalLibrary: "Manage library"
        case .security: "Security"
        }
    }

    private func summary(_ action: ManagementAction) -> String {
        let account = "@\(form.username)"
        return switch action {
        case .control(let run, _): "\(form.library?.settings.name ?? run.library) · \(run.id)"
        case .permission("users:share_with", true):
            "Allow \(account) to see other active users’ names and choose who can access their collections and channels."
        case .permission("users:share_with", false):
            "Hide the people picker for \(account). Existing selections stay in effect until the owner changes visibility."
        case .permission(let name, _): "\(account) · \(name)"
        case .end(let row): "\(account) · \(row.deviceName ?? "Unknown device") · \(row.id)"
        case .removeUser: "\(account) will be deleted. This cannot be undone."
        case .savePolicy: form.allLibraries ? "\(account) will have access to all present and future libraries." :
            "\(account) will have access to \(form.selectedLibraries.count) selected libraries."
        case .saveRoles: "Replace the role assignments for \(account) with \(form.selectedRoles.count) selected roles."
        case .saveUser: form.user != nil && !password.isEmpty ? "Change the password and sign out \(account) on all devices." : account
        case .saveLibrary: form.configuration.name
        case .removeLibrary: "Remove \(form.library?.settings.name ?? "this library") from the server."
        case .saveSecurity: "These settings apply across the server."
        }
    }

    @ViewBuilder private var account: some View {
        @Bindable var edit = form
        let creating = form.user == nil
        let allowed = form.allows(creating ? "users:create" : "users:update")
        Section("Account") {
            if creating {
                TextField("Username", text: $edit.username).textInputAutocapitalization(.never).autocorrectionDisabled()
            } else {
                Text("@\(form.username)")
            }
            TextField("Display name", text: $edit.details.displayName)
            TextField("Email", text: optionalString($edit.details.email))
                .keyboardType(.emailAddress).textInputAutocapitalization(.never).autocorrectionDisabled()
            TextField("Avatar URL", text: optionalString($edit.details.avatarUrl))
                .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
            Toggle("Active", isOn: $edit.details.active).disabled(form.isSelf)
            if !form.isSelf && allowed {
                SecureField(creating ? "Password" : "New password, optional", text: $password)
                    .textContentType(.newPassword)
            }
            if allowed {
                Button(creating ? "Create account" : "Save account") { confirmation = .saveUser }
                    .disabled(form.details.displayName.isEmpty || (creating && (password.isEmpty || form.username.isEmpty)))
            }
        }
        .disabled(!allowed)
        if !form.roles.isEmpty {
            Section("Roles") {
                ForEach(form.roles, id: \.id) { role in
                    Toggle(role.name, isOn: selected(role.id, in: $edit.selectedRoles))
                }
                if !creating { Button("Save roles") { confirmation = .saveRoles } }
            }
        }
        if let access = form.access, !form.permissions.isEmpty {
            Section("Permissions") {
                ForEach(form.permissions, id: \.name) { permission in
                    Menu {
                        Button("Grant") { confirmation = .permission(permission.name, true) }
                        Button("Deny") { confirmation = .permission(permission.name, false) }
                    } label: {
                        LabeledContent(permission.name == "users:share_with" ? AdministrationListPage.permissionLabel(permission.name) : permission.name, value: access.granted.contains(permission.name) ? "Granted" :
                                       (access.denied.contains(permission.name) ? "Denied" : "Not set"))
                    }
                }
            }
        }
        if form.policy != nil {
            Section("Library access") {
                Toggle("All libraries", isOn: $edit.allLibraries)
                if !form.allLibraries {
                    ForEach(form.choices, id: \.id) { choice in
                        Toggle(choice.settings.name, isOn: selected(choice.id, in: $edit.selectedLibraries))
                    }
                }
                Button("Save library access") { confirmation = .savePolicy }
            }
        }
        if !form.signIns.isEmpty {
            Section("Active sign-ins") {
                ForEach(form.signIns, id: \.id) { row in
                    Button(role: .destructive) { confirmation = .end(row) } label: {
                        Text("End sign-in · \(row.deviceName ?? "Unknown device") · \(row.id.suffix(6))")
                    }
                }
            }
        }
        if !creating, !form.isSelf, form.allows("users:delete") {
            Button("Delete account", role: .destructive) { confirmation = .removeUser }
        }
    }

    private var libraryKind: Binding<LibraryTypeChoice> {
        Binding(get: {
            if personal { return .personal }
            return form.configuration.kind == .movie ? .movies : .series
        }, set: { kind in
            guard form.target == .library(nil) else { return }
            if kind == .personal {
                guard !personal, let browser, browser.canCreate else { return }
                browser.deselect()
                personal = true
                let visit = browser.screen.visit
                Task { await browser.act(.go(.create), shown: visit) }
            } else {
                if personal { browser?.deselect() }
                personal = false
                roots = []
                form.configuration.kind = kind == .movies ? .movie : .series
            }
        })
    }

    @ViewBuilder private var library: some View {
        @Bindable var edit = form
        let creating = form.library == nil
        let allowed = form.allows(creating ? "libraries:create" : "libraries:update")
        Section("Library") {
            TextField("Name", text: $edit.configuration.name)
            Picker("Type", selection: libraryKind) {
                ForEach(LibraryTypeChoice.offered(creating: creating, browser: browser), id: \.self) { type in
                    Text(type.rawValue).tag(type)
                }
            }
            .disabled(!creating)
            if !personal {
                libraryOptions
                if allowed { saveLibrary }
            }
        }
        .disabled(!allowed)
        if personal, creating, allowed {
            if let browser, browser.canCreate {
                PersonalLibraryFolders(browser: browser, selected: $roots)
                saveLibrary
            } else {
                Text("The server could not confirm access. Reopen Libraries to check the result.")
            }
        }
        if !creating { libraryActions }
    }

    private var saveLibrary: some View {
        Button("Save library") { confirmation = .saveLibrary }
            .disabled(personal && (roots.isEmpty || form.configuration.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
    }

    @ViewBuilder private var libraryOptions: some View {
        @Bindable var edit = form
        TextField("Server folders, one per line", text: $edit.configuration.folders, axis: .vertical)
            .textInputAutocapitalization(.never).autocorrectionDisabled()
        Toggle("Enabled", isOn: $edit.configuration.enabled)
        Toggle("Automatic scans", isOn: $edit.configuration.autoScan)
        Toggle("Watch for changes", isOn: $edit.configuration.watchForChanges)
        Toggle("Analyze on scan", isOn: $edit.configuration.analyzeOnScan)
        LabeledContent("Scan interval in minutes") {
            TextField("Minutes", value: $edit.configuration.scanIntervalMinutes, format: .number)
                .keyboardType(.numberPad).multilineTextAlignment(.trailing)
        }
        LabeledContent("Maximum retries") {
            TextField("Retries", value: $edit.configuration.maxRetryAttempts, format: .number)
                .keyboardType(.numberPad).multilineTextAlignment(.trailing)
        }
        LabeledContent("Movie batch size") {
            TextField("Items", value: $edit.configuration.movieRefBatchSize, format: .number)
                .keyboardType(.numberPad).multilineTextAlignment(.trailing)
        }
    }

    @ViewBuilder private var libraryActions: some View {
        if form.allows("libraries:scan") {
            Section("Active scans") {
                Button("Check active scans") { Task { await form.checkScans() } }
                if let message = form.scanMessage { Text(message) }
                if let scans = form.scans {
                    if scans.isEmpty { Text("No active scans") }
                    ForEach(scans, id: \.id) { run in
                        VStack(alignment: .leading) {
                            Text("\(run.phase.label) · \(run.id.suffix(6))")
                            Text("\(run.completed) of \(run.total) items · \(run.failed) need attention")
                                .font(.caption)
                            HStack {
                                if run.phase == .paused {
                                    Button("Resume") { confirmation = .control(run, .resume) }
                                } else {
                                    Button("Pause") { confirmation = .control(run, .pause) }
                                }
                                Spacer()
                                Button("Cancel scan", role: .destructive) { confirmation = .control(run, .cancel) }
                            }
                            .buttonStyle(.borderless)
                        }
                    }
                }
            }
        }
        if form.allows("libraries:delete") {
            Button("Delete library", role: .destructive) { confirmation = .removeLibrary }
        }
    }

    @ViewBuilder private var security: some View {
        @Bindable var edit = form
        if let settings = Binding($edit.rules) {
            passwordRules("Administrator passwords", settings.adminPasswordPolicy)
            passwordRules("User passwords", settings.userPasswordPolicy)
            let pin = settings.pinPolicy
            Section("Numeric PINs") {
                Stepper("Minimum digits · \(pin.wrappedValue.minLength)", value: pin.minLength, in: 4...16)
                Stepper("Maximum digits · \(pin.wrappedValue.maxLength)", value: pin.maxLength, in: 4...16)
                Toggle("Reject repeated digits", isOn: pin.rejectRepeatedDigits)
                Stepper("Maximum repeats · \(pin.wrappedValue.maxConsecutiveIdentical)", value: pin.maxConsecutiveIdentical, in: 1...15)
                Toggle("Reject sequential digits", isOn: pin.rejectSequentialDigits)
            }
            let trust = settings.deviceTrustPolicy
            Section("Device trust") {
                Toggle("Remember by default", isOn: trust.rememberDeviceDefault)
                Stepper("Days · \(trust.wrappedValue.trustDurationDays)", value: trust.trustDurationDays, in: 1...365)
                Stepper("PIN attempts · \(trust.wrappedValue.pinMaxAttempts)", value: trust.pinMaxAttempts, in: 1...10)
                Stepper("Lockout minutes · \(trust.wrappedValue.pinLockoutMinutes)", value: trust.pinLockoutMinutes, in: 1...1440)
            }
            Button("Save settings") { confirmation = .saveSecurity }
        }
    }

    private func passwordRules(_ title: String, _ rules: Binding<PasswordDraft>) -> some View {
        Section(title) {
            Toggle("Enforce", isOn: rules.enforce)
            LabeledContent("Minimum characters") {
                TextField("Minimum", value: rules.minLength, format: .number)
                    .keyboardType(.numberPad).multilineTextAlignment(.trailing)
            }
            Toggle("Require uppercase letters", isOn: rules.requireUppercase)
            Toggle("Require lowercase letters", isOn: rules.requireLowercase)
            Toggle("Require numbers", isOn: rules.requireNumber)
            Toggle("Require special characters", isOn: rules.requireSpecial)
        }
    }

    private func selected(_ id: String, in set: Binding<Set<String>>) -> Binding<Bool> {
        Binding(get: { set.wrappedValue.contains(id) }, set: { enabled in
            if enabled { set.wrappedValue.insert(id) } else { set.wrappedValue.remove(id) }
        })
    }

    private func optionalString(_ value: Binding<String?>) -> Binding<String> {
        Binding(get: { value.wrappedValue ?? "" }, set: { value.wrappedValue = $0 })
    }
}
