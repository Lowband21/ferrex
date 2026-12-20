import SwiftUI
import FerrexConnectFfi

/// Inspect private programming without taking over a playing device.
struct ChannelsRoot: View {
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?

    var body: some View {
        if let features = store?.features, let session = features.session, let shell {
            if session.fullAccess {
                ChannelList(features: features, session: session, navigator: PhoneShellBrowseNavigator(shell: shell))
                    .id(session.generation)
            } else {
                ContentUnavailableView("Password sign-in required", systemImage: "person.badge.key")
            }
        } else {
            UnavailableSurface(.channels)
        }
    }
}

private struct ChannelList: View {
    @Environment(WatchParty.self) private var party: WatchParty?
    let features: LiveFeatureData
    let session: FeatureSession
    let navigator: PhoneShellBrowseNavigator
    @State private var directory: ChannelDirectory?
    @State private var selected: ChannelSelection?
    @State private var archive: ChannelCard?
    @State private var composing = false
    @State private var refreshAfterSave = false
    @State private var reading = false
    @State private var message: String?
    @State private var revision = 0
    @State private var readID = 0

    var body: some View {
        List {
            if reading { ProgressView("Checking channels…") }
            if let message {
                Text(message)
                Button("Refresh channels") { revision &+= 1 }
            }
            if let directory {
                if directory.client.support().collections {
                    Button("New channel from a collection") { composing = true }
                }
                if directory.cards.isEmpty {
                    ContentUnavailableView("No channels", systemImage: "tv")
                }
                ForEach(directory.cards, id: \.id) { card in
                    Section {
                        HStack {
                            Button {
                                if selected?.detail.card.id == card.id { selected = nil }
                                else { open(card, directory) }
                            } label: {
                                VStack(alignment: .leading) {
                                    Text(card.title)
                                    if card.archived { Text("Archived").font(.caption) }
                                    if directory.mode?.active == card.id {
                                        Text(directory.mode?.onThisDevice == true ? "Selected here" : "Selected on another device")
                                            .font(.caption)
                                    }
                                }
                            }
                            .disabled(card.archived || card.unavailable)
                            Spacer()
                            Button(card.archived ? "Restore" : "Archive") { archive = card }
                                .font(.caption)
                                .disabled(card.unavailable)
                        }
                        .buttonStyle(.borderless)
                        if let selected, selected.detail.card.id == card.id {
                            if let party, party.room?.programme != nil && !card.archived && !card.unavailable {
                                Button {
                                    guard session == features.session else { return }
                                    party.offerChannel(card.id, revision: card.revision, title: card.title)
                                } label: { Label("Watch party…", systemImage: "person.2") }
                            }
                            programme(selected)
                        }
                    }
                    .listRowBackground(ShellPalette.bar)
                }
            }
        }
        .disabled(reading)
        .scrollContentBackground(.hidden)
        .background(ShellPalette.canvas)
        .tint(ShellPalette.accent)
        .task(id: revision) { await load() }
        .task(id: selected?.validUntil) {
            guard let deadline = selected?.validUntil, selected?.forecast?.stale == false else { return }
            do { try await Task.sleep(until: deadline, clock: .continuous) } catch { return }
            guard selected?.validUntil == deadline, session == features.session else { return }
            selected = nil
            message = "The programme needs a fresh forecast."
        }
        .refreshable { if !reading { revision &+= 1 } }
        .confirmationDialog(archive?.archived == true ? "Restore channel?" : "Archive channel?",
                            isPresented: Binding(get: { archive != nil }, set: { if !$0 { archive = nil } }),
                            titleVisibility: .visible, presenting: archive) { card in
            Button(card.archived ? "Restore" : "Archive") { setArchive(card) }
        } message: { card in
            Text(card.title)
        }
        .sheet(isPresented: $composing, onDismiss: {
            if refreshAfterSave { refreshAfterSave = false; revision &+= 1 }
        }) {
            if let directory, features.session == session {
                NewChannel(features: features, directory: directory) { refreshAfterSave = true }
            }
        }
    }

    @ViewBuilder private func programme(_ selection: ChannelSelection) -> some View {
        if !selection.isFresh(at: .now) {
            Button("Forecast changed. Refresh") { revision &+= 1 }
        } else if selection.rows.isEmpty {
            Text("No available programmes")
        } else {
            ForEach(selection.rows) { row in
                if let route = row.route, let title = row.title {
                    Button {
                        guard session == features.session, selection.isFresh(at: .now) else { return }
                        navigator.openDetail(route, title: title, caller: navigator.caller, leaving: nil)
                    } label: {
                        Label(title, systemImage: "info.circle")
                    }
                } else {
                    Text("Unavailable programme")
                }
            }
            if selection.forecast?.more == true { Text("Showing the upcoming programmes").font(.caption) }
        }
    }

    private func load() async {
        readID &+= 1
        let token = readID
        message = nil
        selected = nil
        archive = nil
        directory = nil
        reading = true
        defer { if token == readID { reading = false } }
        do {
            let result = try await features.channels(in: session)
            guard token == readID, features.session == session, !Task.isCancelled else { return }
            directory = result
        } catch {
            if token == readID, !Task.isCancelled { message = "Channels couldn’t be loaded." }
        }
    }

    private func open(_ card: ChannelCard, _ directory: ChannelDirectory) {
        guard features.session == session, !reading else { return }
        let token = readID
        reading = true
        message = nil
        selected = nil
        Task { @MainActor in
            defer { if token == readID { reading = false } }
            let answer = try? await features.channel(card, from: directory)
            guard token == readID, features.session == session else { return }
            selected = answer
            if answer == nil { message = "The channel changed or is unavailable." }
        }
    }

    private func setArchive(_ card: ChannelCard) {
        guard let directory, features.session == session, !reading else { return }
        reading = true
        archive = nil
        selected = nil
        self.directory = nil
        Task { @MainActor in
            do {
                _ = try await features.archiveChannel(card, from: directory)
                revision &+= 1
            } catch {
                reading = false
                message = "The archive change couldn’t be confirmed. Refresh to check its current state."
            }
        }
    }
}

/// Keep the source and its preview together until the user confirms.
/// After an ambiguous write the only next step is a fresh directory.
private struct NewChannel: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let changed: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var sources: [CollectionHeader] = []
    @State private var source = ""
    @State private var title = ""
    @State private var preview: ChannelConfirmation?
    @State private var message: String?
    @State private var busy = false
    @State private var sent = false

    var body: some View {
        NavigationStack {
            Form {
                if busy { ProgressView() }
                if let message { Text(message) }
                if !sent {
                    if let preview {
                        Section(preview.view.title) {
                            ForEach(preview.rows) { row in Text(row.title ?? "Unavailable") }
                            if preview.view.warningCount > 0 {
                                Text("The server reported warnings about this lineup. Check the titles before saving.")
                            }
                        }
                        Button("Save channel") { submit(preview) }
                        Button("Edit selection") { self.preview = nil }
                    } else if !sources.isEmpty {
                        TextField("Channel name", text: $title)
                        Picker("Collection", selection: $source) {
                            ForEach(sources, id: \.id) { row in Text(row.title).tag(row.id) }
                        }
                        Button("Preview") { prepare() }.disabled(title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
            }
            .disabled(busy)
            .navigationTitle("New channel")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(sent ? "Done" : "Cancel") { dismiss() }.disabled(busy)
                }
            }
        }
        .interactiveDismissDisabled(busy)
        .task {
            busy = true
            defer { busy = false }
            do {
                let rows = try await features.directory(in: directory.session)
                sources = rows.filter { $0.owned && $0.personal }
                source = sources.first?.id ?? ""
                if sources.isEmpty { message = "Create a private collection first." }
            } catch { message = "Collections couldn’t be loaded." }
        }
    }

    private func prepare() {
        guard let row = sources.first(where: { $0.id == source }), !busy else { return }
        message = nil
        busy = true
        Task { @MainActor in
            defer { busy = false }
            do {
                let answer = try await features.previewChannel(title: title, collection: row, from: directory)
                guard features.session == directory.session else { dismiss(); return }
                if answer.rows.isEmpty { message = "The collection has no available programmes." }
                else { preview = answer }
            } catch { message = "The collection couldn’t be previewed. Check the name and source." }
        }
    }

    private func submit(_ value: ChannelConfirmation) {
        guard !sent, !busy else { return }
        sent = true
        busy = true
        preview = nil
        Task { @MainActor in
            defer { busy = false }
            do {
                _ = try await features.saveChannel(value, nowMS: Int64(Date().timeIntervalSince1970 * 1000))
                changed()
                dismiss()
            } catch ChannelDeliveryError.uncertain {
                changed()
                message = "The save couldn’t be confirmed. Check Channels before creating another."
            } catch {
                message = "The preview expired or changed. Reopen the collection to preview it again."
            }
        }
    }
}
