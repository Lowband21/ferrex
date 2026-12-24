import SwiftUI
import FerrexConnectFfi
import FerrexPresentationFfi

/// A private source is a server-provided relative path. Never submit the
/// ordinary free-text paths or scan options to this kind of library.
struct PersonalLibraryFolders: View {
    let browser: CatalogBrowser
    @Binding var selected: [String]

    var body: some View {
        let screen = browser.screen
        let send: @MainActor (CatalogBrowser.Command) -> Void = { command in
            Task { await browser.act(command, shown: screen.visit) }
        }
        if screen.busy { ProgressView() }
        if let notice = screen.notice { Text(notice) }
        Section {
            ForEach(selected, id: \.self) { path in
                HStack {
                    Text(path)
                    Spacer()
                    Button("Remove") { selected.removeAll { $0 == path } }.buttonStyle(.borderless)
                }
            }
        } footer: {
            Text("Only you can see the library until you grant access. Ferrex reads the original files in place.")
        }
        Section("Server folders /" + screen.parent) {
            if !screen.parent.isEmpty {
                Button("Up one folder", systemImage: "arrow.up") {
                    send(.folders(screen.parent.split(separator: "/").dropLast().joined(separator: "/")))
                }
            }
            if screen.sources.isEmpty && !screen.busy { Text("No folders here. Go up to select this folder.") }
            LibraryPageButtons(browser: browser, screen: screen)
            ForEach(screen.sources, id: \.name) { source in
                let path = [screen.parent, source.name].filter { !$0.isEmpty }.joined(separator: "/")
                HStack(spacing: 12) {
                    Button { send(.folders(path)) } label: {
                        Label(source.name, systemImage: "folder").frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if source.selectable {
                        Button(selected.contains(path) ? "Remove" : "Choose") {
                            if selected.contains(path) { selected.removeAll { $0 == path } }
                            else { selected.append(path) }
                        }
                    } else { Text("Contains another library").font(.caption) }
                }
                .buttonStyle(.borderless)
            }
        }
    }
}

/// These sections share the administration form, navigation and account
/// checks with the ordinary library settings. Browse never offers writes.
struct PersonalLibrarySettings: View {
    let browser: CatalogBrowser
    @State private var username = ""

    var body: some View {
        let screen = browser.screen
        let send: @MainActor (CatalogBrowser.Command) -> Void = { command in
            Task { await browser.act(command, shown: screen.visit) }
        }
        if let library = browser.selected, browser.managed.contains(library) {
            if screen.busy { ProgressView() }
            if let notice = screen.notice { Text(notice) }
            Section("Library") {
                LabeledContent("Name", value: library.name)
                LabeledContent("Type", value: LibraryTypeChoice.personal.rawValue)
            }
            if case .sharing = screen.visit.route {
                sharing(screen, send: send)
                LibraryPageButtons(browser: browser, screen: screen)
            } else {
                Section {
                    if screen.controls?.scan == true {
                        Button("Scan folders", systemImage: "arrow.triangle.2.circlepath") { send(.scan) }
                    }
                    Button("Manage access", systemImage: "person.2") { send(.go(.sharing(library: library.id))) }
                }
            }
        }
    }

    @ViewBuilder private func sharing(_ screen: CatalogBrowser.Screen,
                                       send: @escaping @MainActor (CatalogBrowser.Command) -> Void) -> some View {
        Section {
            TextField("Exact username", text: $username).autocorrectionDisabled().textInputAutocapitalization(.never)
            Button(username.isEmpty ? "List accounts" : "Find account") { send(.people(username)) }
        } footer: {
            Text("Share with a server account. Other library restrictions still apply.")
        }
        if !screen.busy && screen.people.isEmpty { Text("No accounts found.") }
        ForEach(screen.people, id: \.accountId) { account in
            HStack {
                VStack(alignment: .leading) {
                    Text(account.username)
                    Text(account.eligible ? (account.shared ? "Has access" : "No access") : "Restricted by server policy")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(account.shared ? "Revoke" : "Grant") { send(.share(account)) }
                    .disabled(!account.shared && !account.eligible).buttonStyle(.bordered)
            }
        }
    }
}
