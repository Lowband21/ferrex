import SwiftUI
import FerrexDesign

struct VisibilityButton: View {
    let features: LiveFeatureData
    let session: FeatureSession
    let item: SharingTarget
    let title: String
    var current: ItemVisibility? = nil
    let changed: () -> Void
    @State private var presented = false

    var body: some View {
        Button(current.map { "Visibility · \($0.name)" } ?? "Visibility", systemImage: "person.2") {
            guard features.session == session else { return }
            presented = true
        }
        .sheet(isPresented: $presented) {
            VisibilityEditor(features: features, session: session, item: item, title: title) {
                presented = false
                changed()
            }
        }
    }
}

private struct VisibilityEditor: View {
    let features: LiveFeatureData
    let session: FeatureSession
    let item: SharingTarget
    let title: String
    let saved: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var draft: SharingDraft?
    @State private var error: String?
    @State private var visit = 0
    @State private var saving = false
    @State private var search = ""

    var body: some View {
        NavigationStack {
            FerrexForm {
                if features.session != session {
                    Text("Your session changed. Reopen this item to continue.")
                } else if let error {
                    Section {
                        Text(error)
                        Button("Reload") { visit &+= 1 }
                    }
                } else if let draft {
                    choices(draft)
                    if draft.needsPeople { people(draft) }
                } else {
                    ProgressView("Loading visibility…")
                }
            }
            .disabled(saving)
            .ferrexPageTitle("Visibility")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(saving ? "Saving…" : "Save") { save() }
                        .disabled(saving || draft?.change == nil || features.session != session)
                }
            }
        }
        .interactiveDismissDisabled(saving)
        .task(id: visit) { await load() }
        .task(id: draft?.needsPeople) {
            guard draft?.needsPeople == true else { return }
            do {
                let users = try await features.sharingPeople(in: session)
                guard !Task.isCancelled, draft?.needsPeople == true else { return }
                draft?.selected.formIntersection(users.map(\.id))
                draft?.people = users
            } catch { failed(error) }
        }
    }

    @ViewBuilder
    private func choices(_ value: SharingDraft) -> some View {
        Section {
            ForEach(ItemVisibility.allCases, id: \.self) { choice in
                Button {
                    draft?.visibility = choice
                    if choice != .shared { draft?.people = nil; search = "" }
                } label: {
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(choice.name).font(.headline)
                            Text(choice.explanation).font(.subheadline).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if choice == value.visibility {
                            Image(systemName: "checkmark").accessibilityLabel("Selected")
                        }
                    }
                    .contentShape(Rectangle())
                }
                .disabled(!value.saved.isOwner || (choice == .shared && !value.saved.canChoose))
            }
        } header: {
            Text(title)
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                if value.saved.isOwner && !value.saved.canChoose {
                    Text("An administrator must allow sharing with specific users before you can choose people.")
                }
                if case .playlist = item {
                    Text("Everyone needs access to this Music library. Only you can edit the playlist.")
                } else if case .channel = item {
                    Text("Viewers need access to the libraries and live collections in this channel.")
                } else {
                    Text("Each viewer keeps their own library access and watch progress.")
                }
            }
        }
        if value.visibility != .owner, let progress = value.progress {
            let playlist = value.recordListens != nil
            Section {
                ForEach(ChannelProgressMode.allCases, id: \.self) { mode in
                    Button {
                        draft?.progress = mode
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(mode.rawValue.capitalized).font(.headline)
                                Text(!playlist ? mode.explanation : (mode == .shared
                                    ? "One saved place. Everyone listening can control playback."
                                    : "The first listener controls playback. Guests keep their own place and can listen separately.")).font(.subheadline).foregroundStyle(.secondary)
                            }
                            Spacer()
                            if mode == progress {
                                Image(systemName: "checkmark").accessibilityLabel("Selected")
                            }
                        }
                    }
                    .disabled(!value.saved.isOwner)
                }
            } header: {
                Text(playlist ? "Playlist progress" : "Channel progress")
            } footer: {
                if !playlist {
                    Text("Titles that use library history update each viewer’s own record. Independent titles leave it unchanged.")
                }
                if value.saved.visibility != .owner, value.saved.progress != progress || value.saved.recordListens != value.recordListens {
                    Text(playlist ? "Changing progress or history ends the group. Saved places are kept." : "Changing progress ends the current group. Saved places are kept.")
                }
            }
        }
        if value.visibility == .everyone, let enabled = value.musicAssistant {
            Section {
                Toggle("Include in Music Assistant", isOn: Binding(get: { enabled }, set: { draft?.musicAssistant = $0 }))
                    .disabled(!value.saved.isOwner)
            } footer: {
                Text("Anyone using a Music Assistant key for this library can see the name and current songs, including smart selections. They can keep copies after you turn this off.")
            }
        }
        if let record = value.recordListens {
            Section {
                Toggle("Library history", isOn: Binding(get: { record }, set: { draft?.recordListens = $0 }))
                    .disabled(!value.saved.isOwner)
            } header: {
                Text("Listening history")
            } footer: {
                Text("Turn off library history for Independent listening. You keep your place without adding plays to library history.")
            }
        }
    }

    private func people(_ value: SharingDraft) -> some View {
        Section("People · \(value.selected.count) selected") {
            if let users = value.people {
                if users.isEmpty {
                    Text("No other active users on this server.")
                } else {
                    TextField("Find a user", text: $search).autocorrectionDisabled().textInputAutocapitalization(.never)
                    let filtered = users.filter {
                        search.isEmpty || $0.displayName.localizedCaseInsensitiveContains(search) ||
                            $0.username.localizedCaseInsensitiveContains(search)
                    }
                    if filtered.isEmpty { Text("No matching users") }
                    ForEach(filtered) { user in
                        Button {
                            if value.selected.contains(user.id) { draft?.selected.remove(user.id) }
                            else { draft?.selected.insert(user.id) }
                        } label: {
                            HStack {
                                Image(systemName: value.selected.contains(user.id) ? "checkmark.circle.fill" : "circle")
                                VStack(alignment: .leading) {
                                    Text(user.displayName)
                                    Text("@\(user.username)").font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                        .accessibilityValue(value.selected.contains(user.id) ? "Selected" : "Not selected")
                    }
                }
            } else {
                ProgressView("Loading people…")
            }
        }
    }

    private func failed(_ failure: Error) {
        guard !Task.isCancelled, features.session == session else { return }
        draft = nil
        search = ""
        error = (failure as? SharingError ?? .unavailable).message
    }

    private func load() async {
        error = nil
        do {
            let settings = try await features.visibility(item, in: session)
            guard !Task.isCancelled else { return }
            guard settings.isOwner else { throw SharingError.forbidden }
            if case .playlist(_, _, let revision) = item,
               UInt64(exactly: revision) != settings.revision || settings.recordListens == nil {
                error = "This playlist changed. Reopen it before sharing."
                return
            }
            draft = SharingDraft(settings)
        } catch { failed(error) }
    }

    private func save() {
        guard !saving, let change = draft?.change, features.session == session else { return }
        saving = true
        Task {
            defer { saving = false }
            do {
                _ = try await features.visibility(item, in: session, change: change)
                _ = try features.current(session)
                draft = nil
                saved()
            } catch { failed(error) }
        }
    }
}
