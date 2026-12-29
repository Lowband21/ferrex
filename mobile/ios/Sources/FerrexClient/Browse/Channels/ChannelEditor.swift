import SwiftUI
import FerrexDesign
import FerrexConnectFfi

struct ChannelEditor: View {
    @Bindable var model: ChannelEditorModel
    let features: LiveFeatureData
    let directory: ChannelDirectory
    @Environment(\.dismiss) private var dismiss
    @State private var preview: ChannelConfirmation?
    @State private var reading = false
    @State private var saving = false
    @State private var review = false
    @State private var message: String?
    @State private var discard = false
    @State private var confirmSource = false
    @State private var refresh = 0
    @State private var expired = false
    @State private var episodes: EpisodeTarget?
    @State private var previewChanged = false
    @State private var clearEpisodes = false
    @State private var changingOrder = EditMode.inactive

    private var canReorder: Bool { model.sources.count > 1 || (!model.useFilters && model.items.count > 1) }
    private var busy: Bool { reading || saving }
    private var nowMS: Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    var body: some View {
        NavigationStack { editor }
            .interactiveDismissDisabled(busy || model.uncertain)
            .tint(GuideInk.accent)
            .preferredColorScheme(.dark)
    }

    private var editor: some View {
        let action = VStack(spacing: 0) {
            FerrexFieldGuidance(model.issue).padding(.horizontal)
            footer(label: "Review lineup", enabled: model.issue == nil) { prepare() }
        }
        return ChannelActionLayout(actions: action) { inline in
            Form {
                Section {
                    TextField("Channel name", text: $model.title)
                        .textInputAutocapitalization(.words).submitLabel(.done)
                } header: {
                    Text(model.replacing == nil ? model.kind.label : "Edit channel")
                        .font(.title2.bold()).foregroundStyle(.primary)
                        .textCase(nil).accessibilityAddTraits(.isHeader)
                } footer: {
                    Text(model.savedSource == nil ? model.kind.explanation(collections: model.support.collections) :
                            "You can rename this lineup. Review runs the saved selection again before you save.")
                }
                if let saved = model.savedSource {
                    Section {
                        Label(saved.authored() ? "Saved programming" : "Advanced filters", systemImage: "lock")
                        Text(model.limit == 1 ? "Up to 1 title" : "Up to \(model.limit) titles")
                            .foregroundStyle(GuideInk.quiet)
                        Button("Replace source…") { confirmSource = true }
                    } footer: {
                        Text(saved.authored()
                             ? "Required titles stay in the lineup. You can move them in Edit upcoming."
                             : "Review keeps the original filters, libraries and sort order.")
                    }
                } else {
                    if model.replacingSource {
                        Section {
                            Button("Restore original source") { confirmSource = true }
                        } footer: {
                            Text("Save after review to replace the original source. Your current run keeps its order.")
                        }
                    }
                    sourceInputs
                }
                if let inline { inline.listRowInsets(EdgeInsets()) }
                Section {
                    Button("Discard draft", role: .destructive) { discard = true }
                }
            }
            .listBackToTop()
            .scrollDismissesKeyboard(.interactively)
            .scrollContentBackground(.hidden).background(ShellPalette.canvas)
            .environment(\.editMode, $changingOrder)
            .onChange(of: canReorder) { _, available in
                if !available { changingOrder = .inactive }
            }
            .disabled(busy)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Keep draft") { dismiss() }.disabled(busy)
                }
                if canReorder {
                    ToolbarItem(placement: .confirmationAction) {
                        Button(changingOrder.isEditing ? "Done" : "Reorder") {
                            changingOrder = changingOrder.isEditing ? .inactive : .active
                        }.disabled(busy)
                    }
                }
            }
            .confirmationDialog(model.replacingSource ? "Restore the original source?" : "Replace the saved source?",
                                isPresented: $confirmSource, titleVisibility: .visible) {
                Button(model.replacingSource ? "Restore source" : "Replace source", role: .destructive) {
                    guard !busy, !review, features.session == directory.session,
                          model.setSourceReplacement(!model.replacingSource) else { return }
                    changingOrder = .inactive
                    message = nil
                    preview = nil
                    expired = true
                    refresh &+= 1
                }
                Button("Keep editing", role: .cancel) {}
            } message: {
                Text(model.replacingSource ? "Discard the new picks and filters and keep your edited channel name." :
                     "Start with new picks or filters. Required titles from the old selection won’t carry over. You can restore the original source until you save.")
            }
            .confirmationDialog("Discard this draft?", isPresented: $discard, titleVisibility: .visible) {
                Button("Discard changes", role: .destructive) { model.discarded = true; dismiss() }
            }
            .navigationDestination(isPresented: $review) {
                if let preview { reviewPage(preview) }
            }
            .ferrexFeedback(!review ? message.map { FerrexFeedback("Review lineup", $0) } : nil)
            .task(id: refresh) { await model.load(features, in: directory.session) }
        }
    }

    @ViewBuilder private var sourceInputs: some View {
        switch model.kind {
        case .personal, .reruns: personal
        case .manual:
            Section {
                Picker("Choose titles", selection: $model.useFilters) {
                    Text("Pick titles").tag(false)
                    Text("Use filters").tag(true)
                }
                .modifier(ChannelChoiceStyle())
                .onChange(of: model.useFilters) { _, _ in changingOrder = .inactive }
            }
            if model.useFilters { filterSettings } else { manual }
        case .collection: collection
        }
        if !model.personal {
            Section {
                Stepper(value: $model.limit, in: 1...Int(model.support.maxEntries)) {
                    Text(model.limit == 1 ? "Up to 1 title" : "Up to \(model.limit) titles")
                }
            } footer: {
                if model.kind == .manual && !model.useFilters && model.items.count > model.limit {
                    Text("You picked \(model.items.count) titles. Raise the limit to give each pick room, or check which ones fit in the preview.")
                        .foregroundStyle(GuideInk.accent)
                } else {
                    Text("Series can add several episodes. Check the final order in the preview.")
                }
            }
        }
    }

    @ViewBuilder private var personal: some View {
        Section {
            ForEach(model.sources, id: \.sourceId) { source in
                NavigationLink {
                    SourceSettings(model: model, source: source)
                } label: {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(model.names[source.sourceId] ?? (source.kind == .collection ? "Collection" : "Series"))
                            .font(.headline)
                        if source.progress == .retain && !model.retained.contains(source.sourceId) {
                            Label("Choose where to start", systemImage: "exclamationmark.circle")
                                .font(.callout).foregroundStyle(GuideInk.accent)
                        } else {
                            Text(source.progress.channelLabel).font(.caption).foregroundStyle(GuideInk.quiet)
                        }
                        if source.repeatWhenCaughtUp { Text("Repeat when caught up").font(.caption) }
                        if source.kind == .collection { Text(source.rotation.channelLabel).font(.caption) }
                    }
                }
            }
            .onMove { model.sources.move(fromOffsets: $0, toOffset: $1) }
            .onDelete { model.sources.remove(atOffsets: $0) }
            if model.sources.count < Int(model.options.maxSources) {
                NavigationLink {
                    ChannelPicker(purpose: .edit(model), features: features, session: directory.session)
                } label: { Label("Add series", systemImage: "plus.circle") }
                if model.support.collections {
                    NavigationLink {
                        collectionPicker
                    } label: { Label("Add collection", systemImage: "rectangle.stack.badge.plus") }
                }
            }
        } header: {
            Text("Sources · \(model.sources.count)")
        } footer: {
            if directory.client.extras().episodes {
                Text("To choose episodes, set Watch history to Independent for the series and review your lineup.")
            }
            Text(model.sources.isEmpty && model.replacing != nil
                ? "Removing all sources keeps your current turn and saved progress."
                : "Choose a source to change its watch history or repeats. Add a source again for another turn.")
        }
        Section {
            if model.options.ordered && model.options.shuffled {
                Picker("Source order", selection: $model.shuffle) {
                    Text("In order").tag(false)
                    Text("Shuffled rounds").tag(true)
                }
            }
            Picker("Turn length", selection: $model.turn) {
                ForEach(model.turnOptions, id: \.self) { option in Text(option.rawValue).tag(option) }
            }
            switch model.turn {
            case .item: EmptyView()
            case .episodes:
                Stepper("\(model.count) \(model.count == 1 ? "episode" : "episodes")", value: $model.count,
                        in: 1...max(1, Int(model.options.maxTurnItems)))
            case .duration:
                LabeledContent("Minutes") {
                    TextField("0", text: $model.minutes).keyboardType(.numberPad).multilineTextAlignment(.trailing)
                }
                LabeledContent("Seconds") {
                    TextField("0", text: $model.seconds).keyboardType(.decimalPad).multilineTextAlignment(.trailing)
                }
            }
        } header: { Text("Schedule") } footer: {
            Text(model.shuffle ? "Play every source once, then shuffle for another round."
                               : "Play from top to bottom, then start the next round.")
        }
        resetChoices
    }

    private func undoEpisodes(_ key: String?) {
        guard !busy, !model.uncertain, features.session == directory.session else { return }
        model.undoEpisodeEdits(for: key)
        previewChanged = true
        message = nil
        if review { prepare() }
    }

    @ViewBuilder private var resetChoices: some View {
        if !model.episodeEdits.isEmpty {
            Section {
                if model.episodeEdits.count == 1, let item = model.episodeEdits.values.first {
                    Button("Undo episode changes for \(item.title)") { undoEpisodes(item.id) }
                } else {
                    DisclosureGroup("Episode changes · \(model.episodeEdits.count)") {
                        ForEach(model.episodeEdits.values.sorted { $0.id < $1.id }) { item in
                            Button("Undo episode changes for \(item.title)") { undoEpisodes(item.id) }
                        }
                    }
                    Button("Discard all episode changes", role: .destructive) { clearEpisodes = true }
                        .confirmationDialog("Discard episode changes for every series?", isPresented: $clearEpisodes,
                                            titleVisibility: .visible) {
                            Button("Discard all episode changes", role: .destructive) { undoEpisodes(nil) }
                            Button("Keep editing", role: .cancel) {}
                        }
                }
            } footer: {
                Text("The rest of this draft stays in place.")
            }
            .disabled(busy)
        }
    }

    @ViewBuilder private var filterSettings: some View {
        Section {
            ForEach(model.libraries, id: \.id) { library in
                let selected = model.filterLibraries.contains(library.id)
                Toggle(library.name, isOn: Binding(get: { model.filterLibraries.contains(library.id) },
                                                   set: { model.selectLibrary(library.id, include: $0) }))
                    .disabled(!selected && model.filterLibraries.count == 50)
            }
            if model.libraries.isEmpty {
                Text("No movie or TV libraries are available.")
                Button("Check libraries") { refresh &+= 1 }
            } else if model.filterLibraries.contains(where: { id in !model.libraries.contains(where: { $0.id == id }) }) {
                Button("Remove unavailable libraries") {
                    model.filterLibraries.removeAll { id in !model.libraries.contains(where: { $0.id == id }) }
                }
            }
        } header: { Text("Libraries") }
        Section {
            TextField("Genre contains", text: $model.genre)
            TextField("Title contains", text: $model.matchingTitle)
            TextField("Maximum minutes", text: $model.maximumMinutes).keyboardType(.numberPad)
        } header: { Text("Match all filters") } footer: {
            Text("Leave any field blank to include all matches. The lineup is fixed when you save it.")
        }
    }

    private var manual: some View {
        Section("Titles · \(model.items.count) of 50") {
            ForEach(model.items) { item in
                let title = item.title ?? (item.route == nil ? "Unavailable title" : "Checking title…")
                HStack {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(title)
                        if item.content.kind == .series {
                            Text("Series · Unwatched episodes").font(.caption).foregroundStyle(GuideInk.quiet)
                        }
                    }
                    if !changingOrder.isEditing {
                        Spacer(minLength: 8)
                        Button(role: .destructive) { model.items.removeAll { $0.id == item.id } } label: {
                            Image(systemName: "minus.circle").font(.title3).frame(width: 44, height: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(.borderless)
                        .accessibilityLabel("Remove \(title) from the lineup")
                    }
                }
            }
            .onMove { model.items.move(fromOffsets: $0, toOffset: $1) }
            .onDelete { model.items.remove(atOffsets: $0) }
            if model.items.count < 50 {
                NavigationLink {
                    ChannelPicker(purpose: .edit(model), features: features, session: directory.session)
                } label: { Label("Add titles", systemImage: "plus.circle") }
            }
            if model.items.contains(where: { $0.route == nil }) {
                Button("Check unavailable titles") { refresh &+= 1 }
            }
        }
    }

    private var collection: some View {
        Section("Collection") {
            NavigationLink {
                collectionPicker
            } label: {
                Text(model.collections.first { $0.id == model.collectionID }?.title ?? "Choose a collection")
            }
        }
    }

    private var collectionPicker: some View {
        ChannelCollectionPicker(model: model) { refresh &+= 1 }
    }

    private func footer(label: String, enabled: Bool, action: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button(action: action) {
                HStack {
                    if busy { ProgressView() }
                    Text(busy ? (saving ? "Saving channel…" : "Checking lineup…") : label).bold()
                }.frame(maxWidth: .infinity, minHeight: 32)
            }
            .buttonStyle(BrowsePrimaryAction())
            .disabled(busy || !enabled)
        }
        .padding().background(.ultraThinMaterial)
    }

    private func reviewMessage(_ notice: ChannelReviewNotice) -> String {
        func name(_ source: String) -> String {
            if let label = model.names[source] { return label }
            if let index = model.sources.firstIndex(where: { $0.sourceId == source }) { return "Source \(index + 1)" }
            return "A source"
        }
        switch notice {
        case .limited: return model.savedSource == nil
            ? "Some titles didn’t fit. Raise the lineup limit or adjust your picks."
            : "The saved limit was reached. Check which titles fit before saving."
        case .noEpisodes: return model.savedSource == nil && model.kind == .manual && !model.useFilters
            ? "A series has no unwatched episodes available. Pick individual episodes to rewatch them."
            : "A series has no unwatched episodes available for this lineup."
        case .omitted: return "An unavailable title was left out of the lineup."
        case .empty: return model.savedSource == nil
            ? "There’s nothing to play yet. Adjust your selection to include a playable title."
            : "There are no playable titles in this selection. Refresh after more titles become available."
        case .unavailable(let source): return "\(name(source)) is unavailable. Check the source before saving."
        case .waiting(let source): return "\(name(source)) is waiting for more titles."
        case .startingPoint(let source): return "Choose where to start \(name(source))."
        case .other: return "Check the selection and play order before saving."
        }
    }

    private func reviewFeedback(_ view: ChannelPreviewView) -> [FerrexFeedback] {
        var reports: [FerrexFeedback] = []
        if let message {
            reports.append(FerrexFeedback("Channel preview", message))
        } else if expired || previewChanged {
            reports.append(FerrexFeedback(previewChanged ? "Check the new episode choices." : "This preview expired.",
                                          kind: .warningToast))
        }
        var notes = view.notices.map(reviewMessage)
        if view.needsChoice, !view.notices.contains(where: { if case .startingPoint = $0 { true } else { false } }) {
            notes.append("Choose a starting point for each new source with independent watch history.")
        }
        if !notes.isEmpty {
            reports.append(FerrexFeedback("Check the lineup", notes.joined(separator: "\n\n"), kind: .warningToast))
        }
        return reports
    }

    private func reviewPage(_ confirmation: ChannelConfirmation) -> some View {
        ChannelActionLayout(actions: reviewActions(confirmation)) { inline in
            reviewList(confirmation, inline: inline)
        }
    }

    private func reviewList<Actions: View>(_ confirmation: ChannelConfirmation, inline: Actions?) -> some View {
        let view = confirmation.view
        return List {
            Section {
                Text(view.title).font(.title2.bold())
                Text(model.personal
                    ? (model.replacing == nil ? "Each source gets a turn. What plays next can change as you watch."
                       : "The current turn stays fixed. Upcoming turns can change with your viewing.")
                    : "The saved lineup plays in order and stops at the end. A session already in progress keeps its order.")
                    .foregroundStyle(GuideInk.quiet)
                if model.replacingSource {
                    Label("Saving replaces the original source with this selection.", systemImage: "arrow.triangle.2.circlepath")
                        .foregroundStyle(GuideInk.accent)
                }
                if confirmation.rows.contains(where: { $0.locked }) {
                    Label("Required titles can move within the lineup and must stay included.", systemImage: "lock.fill")
                        .foregroundStyle(GuideInk.quiet)
                }
            }
            if !model.uncertain {
                let choices = confirmation.definition.episodes()
                if !choices.isEmpty {
                    Section {
                        ForEach(choices, id: \.key) { choice in
                            if choice.editable && choice.series != nil {
                                Button {
                                    episodes = EpisodeTarget(choice: choice)
                                } label: {
                                    HStack {
                                        EpisodeSummary(choice: choice).foregroundStyle(ShellPalette.text)
                                        Spacer()
                                        Image(systemName: "slider.horizontal.3")
                                    }
                                }
                                .accessibilityHint("Choose seasons or episodes for this series.")
                                .disabled(busy || expired || previewChanged)
                            } else {
                                EpisodeSummary(choice: choice)
                            }
                        }
                    } header: {
                        Text("Choose episodes")
                    } footer: {
                        Text("Tap a series to choose whole seasons, episode ranges or individual episodes.")
                    }
                }
                resetChoices
            }
            Section("Preview · \(confirmation.rows.count) \(confirmation.rows.count == 1 ? "title" : "titles")") {
                if confirmation.rows.isEmpty {
                    Text(model.personal ? "No turns yet. This channel can wait for new episodes." : "No playable titles in this preview.")
                }
                ForEach(Array(confirmation.rows.enumerated()), id: \.offset) { index, item in
                    let source = item.turn.flatMap { turn in model.names[turn.sourceId] }
                    ProgrammeLine(row: item, number: index + 1, source: source)
                }
            }
            if !model.uncertain && !expired && !previewChanged {
                Button("Refresh preview") { prepare() }.disabled(busy)
            }
            if let inline { inline.listRowInsets(EdgeInsets()) }
        }
        .listBackToTop()
        .scrollContentBackground(.hidden).background(ShellPalette.canvas)
        .navigationTitle("Review lineup").navigationBarTitleDisplayMode(.inline)
        .ferrexFeedback(reviewFeedback(view))
        .navigationBarBackButtonHidden(busy || model.uncertain)
        .sheet(item: $episodes) { target in
            ChannelEpisodeEditor(choice: target.choice, wasEdited: model.episodeEdits[target.id] != nil) { edit in
                model.setEpisodeEdit(edit, for: target.choice)
                previewChanged = true
                prepare()
            }
        }
        .task(id: view.expiresMs) {
            let wait = view.expiresMs > nowMS ? view.expiresMs - nowMS : 0
            expired = wait == 0
            do { try await Task.sleep(for: .milliseconds(min(wait, 86_400_000))) } catch { return }
            if !Task.isCancelled { expired = true }
        }
    }

    @ViewBuilder private func reviewActions(_ confirmation: ChannelConfirmation) -> some View {
        if model.uncertain {
            footer(label: "Return to guide", enabled: true) { dismiss() }
        } else if expired || previewChanged {
            footer(label: "Refresh preview", enabled: true) {
                guard review, preview?.definition === confirmation.definition, expired || previewChanged else { return }
                prepare()
            }
        } else if confirmation.view.needsChoice {
            footer(label: "Edit sources", enabled: true) {
                review = false
            }
        } else {
            footer(label: model.replacing == nil ? "Create channel" : "Save changes",
                   enabled: true) { submit(confirmation) }
                .id(ObjectIdentifier(confirmation.definition))
        }
    }

    private func prepare() {
        guard !busy, !model.uncertain, features.session == directory.session else { return }
        message = nil
        changingOrder = .inactive
        reading = true
        Task { @MainActor in
            defer { reading = false }
            do {
                let fresh = try await model.preview(features, from: directory)
                guard features.session == directory.session else { return }
                preview = fresh
                previewChanged = false
                expired = fresh.view.expiresMs <= nowMS
                review = true
            } catch {
                expired = true
                message = model.episodeEdits.isEmpty
                    ? "The preview couldn’t be confirmed. Check your selections and try again."
                    : "The episode choices couldn’t be checked against these sources. Refresh the preview or undo that series’ episode changes."
            }
        }
    }

    private func submit(_ confirmation: ChannelConfirmation) {
        guard review, preview?.definition === confirmation.definition, !busy, !expired, !previewChanged,
              !model.uncertain, model.savedID == nil, features.session == directory.session else { return }
        guard nowMS < confirmation.view.expiresMs else { expired = true; return }
        saving = true
        message = nil
        Task { @MainActor in
            defer { saving = false }
            do {
                let answer = try await features.saveChannel(confirmation, nowMS: nowMS)
                guard features.session == directory.session else { return }
                model.savedID = answer.channel
                dismiss()
            } catch ChannelDeliveryError.uncertain {
                model.uncertain = true
                message = "The save couldn’t be confirmed. Return to the guide to check before trying again."
            } catch {
                expired = true
                message = "This preview changed. Refresh it before saving."
            }
        }
    }
}

private struct ChannelCollectionPicker: View {
    let model: ChannelEditorModel
    let retry: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var search = ""

    var body: some View {
        List {
            if model.collections.isEmpty {
                Text(model.collectionsFailed ? "Collections couldn’t be loaded." : "No collections available.")
                Button("Refresh collections", action: retry)
            }
            ForEach(model.collections.filter { search.isEmpty || $0.title.localizedCaseInsensitiveContains(search) }, id: \.id) { header in
                Button {
                    if model.personal { model.addSource(series: false, id: header.id, title: header.title) }
                    else { model.collectionID = header.id }
                    dismiss()
                } label: {
                    HStack {
                        Text(header.title).foregroundStyle(ShellPalette.text)
                        Spacer()
                        if model.collectionID == header.id { Image(systemName: "checkmark") }
                        if model.personal && model.sources.contains(where: { $0.kind == .collection && $0.target == header.id }) {
                            Text("Add again").font(.caption)
                        }
                    }.frame(minHeight: 44)
                }
            }
        }
        .listBackToTop()
        .searchable(text: $search, prompt: "Find a collection")
        .navigationTitle("Choose collection")
    }
}
