import SwiftUI

/// The Search destination (Android `PhoneSearchPanel`): the query field, the
/// result tabs, Discover when the server offers it, then status, notices and
/// results. Opening the screen probes support. Only a tap starts Discover.
struct MediaSearchScreen: View {
    let store: BrowseStore
    let model: MediaSearchModel
    let navigator: any BrowseNavigator
    @FocusState private var queryFocused: Bool

    var body: some View {
        let state = model.state
        VStack(spacing: 0) {
            queryField(state)
            tabs(state)
            BrowseRule()
            MediaSearchResults(store: store, model: model, navigator: navigator)
                .id(state.viewportKey)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(BrowsePalette.canvas)
        .task(id: model.bindingRevision) { await model.prepareDiscovery() }
        .task(id: model.pendingRevision) { await model.runPendingSearch() }
    }

    private func queryField(_ state: MediaSearchState) -> some View {
        let model = self.model
        return HStack(spacing: 10) {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(BrowsePalette.muted)
                .accessibilityHidden(true)
            TextField("Titles, episodes, people…", text: Binding(
                get: { MainActor.assumeIsolated { model.state.query } },
                set: { value in MainActor.assumeIsolated { model.editQuery(value) } }))
                .focused($queryFocused)
                .submitLabel(.search)
                .onSubmit { queryFocused = false }
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .foregroundStyle(BrowsePalette.text)
                .disabled(state.phase == .unavailable)
                .accessibilityLabel("Search media")
            if !state.query.isEmpty {
                Button {
                    queryFocused = false
                    model.clear()
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(BrowsePalette.muted)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 52)
    }

    private func tabs(_ state: MediaSearchState) -> some View {
        HStack(spacing: 0) {
            ForEach(MediaSearchTab.allCases, id: \.self) { tab in
                let chosen = state.tab == tab
                Button { model.selectTab(tab) } label: {
                    Text(tab.label)
                        .font(.subheadline.weight(chosen ? .semibold : .regular))
                        .foregroundStyle(chosen ? BrowsePalette.accent : BrowsePalette.muted)
                        .padding(.horizontal, 16)
                        .frame(minHeight: 44)
                        .overlay(alignment: .bottom) {
                            Rectangle().fill(BrowsePalette.accent).frame(height: 2).opacity(chosen ? 1 : 0)
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(chosen ? [.isButton, .isSelected] : .isButton)
            }
            Spacer(minLength: 8)
            if model.supportsDiscovery { discoverButton(state) }
        }
        .padding(.horizontal, 4)
    }

    private func discoverButton(_ state: MediaSearchState) -> some View {
        let label = state.canCancelDiscovery ? "Cancel Discover" : state.canRerunDiscovery ? "Run Discover again" : "Discover"
        let symbol = state.canCancelDiscovery ? "stop.circle" : state.canRerunDiscovery ? "arrow.clockwise" : "sparkles"
        let enabled = state.canCancelDiscovery || state.canRerunDiscovery || state.canDiscover
        return BrowseIconButton(symbol: symbol, label: label, selected: state.mode == .discovery, enabled: enabled,
                                value: "Watch history is not used") {
            if state.canCancelDiscovery {
                model.cancelDiscovery()
            } else if state.canRerunDiscovery {
                Task { await model.rerunDiscovery() }
            } else {
                Task { await model.discover() }
            }
        }
        .padding(.trailing, 8)
    }
}

/// Status, notices and rows for the current query, tab and mode. Its scroll
/// position is retained per results identity.
struct MediaSearchResults: View {
    let store: BrowseStore
    let model: MediaSearchModel
    let navigator: any BrowseNavigator
    @State private var scrolledEntry: String?
    /// The results identity whose retained viewport was applied; until rows
    /// for it arrive (after a relaunch or a new query), scrolling is not recorded.
    @State private var restoredIdentity: String?

    init(store: BrowseStore, model: MediaSearchModel, navigator: any BrowseNavigator) {
        self.store = store
        self.model = model
        self.navigator = navigator
    }

    var body: some View {
        let state = model.state
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    status(state)
                    notices(state)
                    ForEach(Array(state.entries.enumerated()), id: \.element.key) { index, entry in
                        VStack(alignment: .leading, spacing: 8) {
                            if let heading = sectionHeading(state, index) {
                                Text(heading)
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(BrowsePalette.muted)
                                    .accessibilityAddTraits(.isHeader)
                                    .padding(.top, 4)
                            }
                            row(entry, state)
                        }
                        .id(entry.key)
                        .onAppear { Task { await model.rowAppeared(entry.key) } }
                    }
                    more(state)
                }
                .scrollTargetLayout()
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
            .scrollPosition(id: $scrolledEntry, anchor: .top)
            .scrollDismissesKeyboard(.immediately)
            .onChange(of: scrolledEntry) { _, key in
                if restoredIdentity == model.state.viewportKey { record(key) }
            }
            .onAppear { restore(proxy) }
            .onChange(of: state.entries.map(\.key)) { _, _ in restore(proxy) }
        }
    }

    /// Applies the retained viewport once the current results have rows.
    private func restore(_ proxy: ScrollViewProxy) {
        let state = model.state
        guard restoredIdentity != state.viewportKey, !state.entries.isEmpty else { return }
        restoredIdentity = state.viewportKey
        guard let target = store.viewports.viewport(for: state.viewportKey)?.target(in: state.entries.map(\.key)) else {
            return
        }
        scrolledEntry = target
        proxy.scrollTo(target, anchor: .top)
    }

    @ViewBuilder
    private func status(_ state: MediaSearchState) -> some View {
        switch state.phase {
        case .idle:
            BrowseStatusBand(title: "Enter at least two characters to search the current server.")
        case .keepTyping:
            BrowseStatusBand(title: "Keep typing to start search.")
        case .unavailable:
            BrowseStatusBand(title: "Search is unavailable until the protected connection is ready.", tone: .error)
        case .loadingFirst:
            BrowseStatusBand(title: state.mode == .search ? "Searching for “\(state.query.trimmingCharacters(in: .whitespaces))”…"
                                                          : "Discover is running",
                             message: state.mode == .discovery ? "Watch history is not used." : "", loading: true)
        case .ready:
            switch state.outcome {
            case .noResults(let query):
                BrowseStatusBand(title: "No results",
                                 message: "No available media matched “\(query)”. Try a title, episode number, or person name.")
            case .failure(let failure):
                BrowseStatusBand(title: failure.kind.title, message: failure.message, tone: .error,
                                 action: retryAction(state, label: "Retry search"))
                MediaSearchRecoveryRow(store: store, model: model, attempted: [])
            case .results:
                if state.entries.isEmpty {
                    BrowseStatusBand(title: "No \(state.tab.label.lowercased()) in these results.")
                }
            case nil:
                EmptyView()
            }
        }
    }

    @ViewBuilder
    private func notices(_ state: MediaSearchState) -> some View {
        if let page = state.outcome?.page {
            if let discovery = page.discovery {
                if let interpretation = discovery.interpretation {
                    Text(interpretation).font(.body)
                }
                if let last = discovery.lastChange {
                    Text("Last change · \(last)").font(.caption).foregroundStyle(BrowsePalette.muted)
                }
                if let review = discovery.reviewID {
                    DiscoveryFollowUp(model: model, review: review).id(review)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text(discovery.coverage)
                    if let requirements = discovery.requirements { Text(requirements) }
                    ForEach(discovery.notices, id: \.self) { Text($0) }
                }
                .font(.caption)
                .foregroundStyle(BrowsePalette.muted)
                .accessibilityElement(children: .combine)
            }
            if page.staleCache {
                BrowseStatusBand(title: "Cache needs retry",
                                 message: "Cache misses stay visible and can be repaired with Retry sync.", tone: .stale)
                MediaSearchRecoveryRow(store: store, model: model, attempted: [])
            }
        }
    }

    private func sectionHeading(_ state: MediaSearchState, _ index: Int) -> String? {
        guard state.mode == .search, case .resolved(let result) = state.entries[index].row,
              let section = result.section else { return nil }
        if index > 0, case .resolved(let previous) = state.entries[index - 1].row, previous.section == section {
            return nil
        }
        return section.label
    }

    @ViewBuilder
    private func row(_ entry: MediaSearchEntry, _ state: MediaSearchState) -> some View {
        switch entry.row {
        case .resolved(let result):
            Button {
                let caller = navigator.caller
                guard let route = model.route(forEntry: entry.key) else { return }
                navigator.openDetail(route, title: result.title, caller: caller, leaving: store.anchor(for: .search))
            } label: {
                HStack(alignment: .top, spacing: 12) {
                    BrowseArtwork(key: result.poster, images: store.images)
                        .aspectRatio(2.0 / 3.0, contentMode: .fit)
                        .frame(width: 64)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(MediaSearchResults.highlighted(result.title, result.highlights))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(BrowsePalette.text)
                            .lineLimit(2)
                        Text(result.subtitle)
                            .font(.caption)
                            .foregroundStyle(BrowsePalette.muted)
                            .lineLimit(2)
                        if !result.facts.isEmpty {
                            Text("Catalog facts: " + result.facts.joined(separator: " • "))
                                .font(.caption)
                                .foregroundStyle(BrowsePalette.muted)
                        }
                        if let interpretation = result.interpretation {
                            Text(interpretation)
                                .font(.caption)
                                .foregroundStyle(BrowsePalette.muted)
                        }
                    }
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Image(systemName: "chevron.right")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(BrowsePalette.muted)
                        .padding(.top, 4)
                }
                .padding(.leading, result.isEpisodeMatch ? 20 : 0)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(result.title)
            .accessibilityValue(([result.subtitle] + result.facts + [result.interpretation ?? ""])
                .filter { !$0.isEmpty }.joined(separator: ", "))
            .accessibilityHint("Opens details")
            .accessibilityAddTraits(.isButton)
        case .cacheMiss(let miss):
            BrowseStatusBand(title: miss.title, message: miss.message, tone: .stale)
            MediaSearchRecoveryRow(store: store, model: model, attempted: miss.attemptedLibraries,
                                   retriesSync: miss.retryable)
        }
    }

    @ViewBuilder
    private func more(_ state: MediaSearchState) -> some View {
        if let failure = state.appendError {
            BrowseStatusBand(title: "More results unavailable", message: failure.message, tone: .error)
        }
        if state.appending {
            BrowseStatusBand(title: "Loading more results", loading: true)
        } else if state.canLoadMore || state.appendError != nil {
            let retrying = state.appendError != nil
            Button {
                Task { if retrying { await model.retry() } else { await model.loadMore() } }
            } label: {
                Label(retrying ? "Retry more results" : "Load more results",
                      systemImage: retrying ? "arrow.clockwise" : "arrow.down")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(BrowsePalette.accent)
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(retrying ? !state.canRetry : !state.canLoadMore)
        }
    }

    /// Retry while the state offers it; nil otherwise.
    private func retryAction(_ state: MediaSearchState, label: String) -> BrowseBandAction? {
        guard state.canRetry else { return nil }
        let model = self.model
        return BrowseBandAction(label: label, symbol: "arrow.clockwise") { Task { await model.retry() } }
    }

    private func record(_ key: String?) {
        let state = model.state
        guard let key, let index = state.entries.firstIndex(where: { $0.key == key }) else { return }
        store.viewports.record(BrowseViewport(item: key, index: index), for: state.viewportKey)
    }

    /// The title with the source's highlight ranges (UTF-16 offsets) emphasized.
    static func highlighted(_ title: String, _ ranges: [Range<Int>]) -> AttributedString {
        var attributed = AttributedString(title)
        let utf16 = title.utf16
        for range in ranges where range.lowerBound >= 0 && range.upperBound <= utf16.count && !range.isEmpty {
            let lower = utf16.index(utf16.startIndex, offsetBy: range.lowerBound)
            let upper = utf16.index(utf16.startIndex, offsetBy: range.upperBound)
            guard let start = AttributedString.Index(lower, within: attributed),
                  let end = AttributedString.Index(upper, within: attributed), start < end else { continue }
            attributed[start..<end].foregroundColor = BrowsePalette.accent
            attributed[start..<end].inlinePresentationIntent = .stronglyEmphasized
        }
        return attributed
    }
}

/// Search recovery (SRCH-04, Android's `SearchActionRow`): Retry sync (the
/// library sync, then the search again), Clear search, and the host's library
/// recovery actions (cache clearing, server and connection changes,
/// diagnostics) when it offers them. Icons with labels, no boxes.
struct MediaSearchRecoveryRow: View {
    let store: BrowseStore
    let model: MediaSearchModel
    /// The cached library roots a cache miss tried.
    let attempted: [BrowseID]
    var retriesSync = true

    var body: some View {
        let library = store.library.selectedLibrary
        let host = store.recovery?.actions(for: library) ?? []
        VStack(alignment: .leading, spacing: 4) {
            if !attempted.isEmpty {
                Text("Attempted \(attempted.count) cached library root\(attempted.count == 1 ? "" : "s").")
                    .font(.caption)
                    .foregroundStyle(BrowsePalette.muted)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 16) {
                    if retriesSync {
                        action("Retry sync", "arrow.triangle.2.circlepath") {
                            Task {
                                await store.library.retrySync()
                                await model.searchAgain()
                            }
                        }
                    }
                    action("Clear search", "xmark.circle") { model.clear() }
                    ForEach(host, id: \.self) { recovery in
                        action(recovery.label, recovery.symbol) {
                            Task { await store.recovery?.perform(recovery, library: library) }
                        }
                    }
                }
            }
        }
    }

    private func action(_ label: String, _ symbol: String, _ perform: @escaping @MainActor () -> Void) -> some View {
        Button(action: perform) {
            Label(label, systemImage: symbol)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(BrowsePalette.accent)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// SwiftUI discards the draft when a different proposal replaces its parent.
private struct DiscoveryFollowUp: View {
    let model: MediaSearchModel
    let review: UUID
    @State private var text = ""
    @FocusState private var editing: Bool
    private var change: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var ready: Bool { !change.isEmpty && change.utf8.count <= 512 && model.state.discoveryStatus == .complete }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                TextField("What should change?", text: $text, axis: .vertical)
                    .lineLimit(1...4)
                    .focused($editing)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("discovery-follow-up")
                    .disabled(model.state.discoveryStatus == .running)
                Button("Update picks") {
                    let instruction = change
                    editing = false
                    Task { await model.followUp(review: review, instruction: instruction) }
                }
                .buttonStyle(.bordered)
                .disabled(!ready)
            }
            if change.utf8.count > 512 {
                Text("Shorten your follow-up to continue.").font(.caption)
            } else if let error = model.state.followUpError {
                Text(error).font(.caption)
            }
        }
    }
}
