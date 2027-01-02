import SwiftUI
import FerrexDesign
import FerrexConnectFfi
import FerrexPresentationFfi

/// Focused editor for a selected administration row. The original list and
/// account navigation remain owned by the existing settings pages.
struct ManagementSheet: View {
    let form: ManagementForm
    let browser: CatalogBrowser?
    @Environment(\.scenePhase) private var phase
    @State private var catalogKind: LibraryTypeChoice?
    private var personal: Bool { catalogKind != nil }
    private var privateFolder: Bool { managing || catalogKind == .personal }
    @State private var roots = [String]()
    private var busy: Bool { form.busy || ((personal || managing) && browser?.screen.busy == true) }
    private var managing: Bool {
        if case .personalLibrary = form.target { return true }
        return false
    }
    @State private var confirmation: ManagementAction?
    @State private var password = ""
    @Environment(\.dismiss) private var dismiss

    private var feedback: [FerrexFeedback] {
        guard form.source.session == form.session else { return [] }
        var reports: [FerrexFeedback] = []
        if let message = form.message {
            reports.append(FerrexFeedback(message, kind: form.confirmed ? .toast : .alert))
        }
        if let message = form.scanMessage, !form.finished {
            reports.append(FerrexFeedback("Active scans", message, kind: .warningToast, action: FerrexStatusAction("Retry") {
                Task { await form.checkScans() }
            }))
        }
        if (personal || managing), let report = browser?.screen.feedback {
            reports.append(report)
        }
        return reports
    }

    var body: some View {
        NavigationStack {
            FerrexForm {
                if form.session != form.source.session {
                    Text("The account or its access changed. Reopen settings.")
                } else {
                    if form.ready && !form.finished {
                        if let reason = form.readOnly { Text(reason) }
                        switch form.target {
                        case .user: account
                        case .library: library
                        case .personalLibrary(let id):
                            if let browser, browser.selected?.id == id, browser.managed.contains(where: { $0.id == id }) {
                                PersonalLibrarySettings(browser: browser)
                            } else {
                                Text("The server could not confirm access to this library.")
                            }
                        case .security: security.disabled(!form.allows("server:update_settings"))
                        }
                    }
                }
            }
            .listBackToTop()
            .toggleStyle(.ferrex)
            .disabled(busy)
            .ferrexFeedback(feedback)
            .ferrexPageTitle(title)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    if busy { ProgressView().accessibilityLabel("Checking with the server") }
                }
                ToolbarItem(placement: .cancellationAction) {
                    if managing, let browser, case .sharing = browser.screen.visit.route {
                        Button("Back") {
                            let visit = browser.screen.visit
                            Task { await browser.act(.back, shown: visit) }
                        }.disabled(busy)
                    } else {
                        Button(managing || form.finished || form.readOnly != nil ? "Done" : "Cancel") { dismiss() }.disabled(busy)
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
                              let browser, browser.belongs(to: form.source), browser.canAdd(catalogKind?.preset), browser.screen.preset == catalogKind?.preset, browser.screen.visit.route == .create else { return }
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
        .privacySensitive(privateFolder)
        .overlay { if privateFolder && phase != .active { Color.black.ignoresSafeArea() } }
        .interactiveDismissDisabled(busy)
        .task { await form.load() }
        .onServerReturn { if form.scanMessage != nil { Task { await form.checkScans() } } }
        .onDisappear { password = "" }
    }

    private var title: String {
        switch form.target {
        case .user(nil): "New account"
        case .user: form.readOnly == nil ? "Manage account" : "Account"
        case .library(nil): "New library"
        case .library, .personalLibrary: form.readOnly == nil ? "Manage library" : "Library"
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
            if form.setsPassword {
                SecureField(creating ? "Password" : "New password, optional", text: $password)
                    .textContentType(.newPassword)
            }
            if form.edits {
                Button(creating ? "Create account" : "Save account") { confirmation = .saveUser }
                    .disabled(form.details.displayName.isEmpty || (creating && (password.isEmpty || form.username.isEmpty)))
            }
        }
        .disabled(!form.edits)
        let roles = form.roles.filter { form.turnable.contains($0.id) || form.selectedRoles.contains($0.id) }
        if !roles.isEmpty {
            Section("Roles") {
                ForEach(roles, id: \.id) { role in
                    Toggle(role.name, isOn: selected(role.id, in: $edit.selectedRoles))
                        .disabled(!form.turnable.contains(role.id))
                }
                if !creating, !form.turnable.isEmpty { Button("Save roles") { confirmation = .saveRoles } }
            }
        }
        if let access = form.access, !form.permissions.isEmpty {
            Section("Permissions") {
                ForEach(form.permissions, id: \.name) { permission in
                    let label = permission.name == "users:share_with"
                        ? AdministrationListPage.permissionLabel(permission.name) : permission.name
                    let row = LabeledContent(label, value: access.granted.contains(permission.name) ? "Granted" :
                                             (access.denied.contains(permission.name) ? "Denied" : "Not set"))
                    if form.overrides {
                        Menu {
                            // Nobody gives what they do not have.
                            if form.allows(permission.name) {
                                Button("Grant") { confirmation = .permission(permission.name, true) }
                            }
                            Button("Deny") { confirmation = .permission(permission.name, false) }
                        } label: { row }
                    } else {
                        row
                    }
                }
            }
        } else if form.isAdministrator, form.access?.administrator == true {
            Section("Permissions") {
                Text("An administrator may do everything. There are no permissions to allow or deny.")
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
                if form.decides { Button("Save library access") { confirmation = .savePolicy } }
            }
            .disabled(!form.decides)
        } else if form.hidesLibraries {
            Section("Library access") {
                Text("You do not see every library that this account can use. Somebody who does can change its library access.")
            }
        }
        if !form.signIns.isEmpty {
            Section("Active sign-ins") {
                ForEach(form.signIns, id: \.id) { row in
                    let device = "\(row.deviceName ?? "Unknown device") · \(row.id.suffix(6))"
                    if form.endsSignIns {
                        Button(role: .destructive) { confirmation = .end(row) } label: { Text("End sign-in · \(device)") }
                    } else {
                        Text(device)
                    }
                }
            }
        }
        if form.deletes {
            Button("Delete account", role: .destructive) { confirmation = .removeUser }
        } else if form.isAdministrator, !form.isSelf, form.access?.administrator == true {
            Text("To delete this account, take the administrator role away from it first.")
        }
    }

    private var libraryKind: Binding<LibraryTypeChoice> {
        Binding(get: {
            if let catalogKind { return catalogKind }
            return form.configuration.kind == .movie ? .movies : .series
        }, set: { kind in
            guard form.target == .library(nil) else { return }
            if kind == .personal || kind.preset != nil {
                guard catalogKind != kind, let browser, browser.canAdd(kind.preset) else { return }
                browser.deselect()
                catalogKind = kind
                roots = []
                let visit = browser.screen.visit
                Task { await browser.act(.adding(kind.preset), shown: visit) }
            } else {
                if personal { browser?.deselect() }
                catalogKind = nil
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
            .ferrexMenuPicker()
            .disabled(!creating)
            if !personal {
                libraryOptions
                if allowed { saveLibrary }
            }
        }
        .disabled(!allowed)
        if personal, creating, allowed {
            if let browser, browser.canAdd(catalogKind?.preset) {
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
        LabeledContent("Scan interval") {
            HStack(spacing: 4) {
                TextField("Minutes", value: $edit.configuration.scanIntervalMinutes, format: .number)
                    .keyboardType(.numberPad).multilineTextAlignment(.trailing)
                Text("minutes")
            }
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
                number("Minimum digits", pin.minLength, in: 4...16)
                number("Maximum digits", pin.maxLength, in: 4...16)
                Toggle("Reject repeated digits", isOn: pin.rejectRepeatedDigits)
                number("Maximum repeats", pin.maxConsecutiveIdentical, in: 1...15)
                Toggle("Reject sequential digits", isOn: pin.rejectSequentialDigits)
            }
            let trust = settings.deviceTrustPolicy
            Section("Device trust") {
                Toggle("Remember by default", isOn: trust.rememberDeviceDefault)
                number("Days", trust.trustDurationDays, in: 1...365)
                number("PIN attempts", trust.pinMaxAttempts, in: 1...10)
                number("Lockout minutes", trust.pinLockoutMinutes, in: 1...1440)
            }
            if form.allows("server:update_settings") { Button("Save settings") { confirmation = .saveSecurity } }
        }
    }

    /// A stepper that is off looks like one that is on, so somebody who may only look gets the number alone.
    @ViewBuilder
    private func number<Value: BinaryInteger>(_ title: String, _ value: Binding<Value>, in range: ClosedRange<Value>) -> some View {
        let now = value.wrappedValue.formatted()
        if form.allows("server:update_settings") {
            let label = "\(title) · \(now)"
            Stepper(label, value: value, in: range)
        } else {
            LabeledContent(title, value: now)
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
