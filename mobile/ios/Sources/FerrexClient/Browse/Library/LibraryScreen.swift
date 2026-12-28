import SwiftUI
import FerrexPresentationFfi

/// The Libraries destination (Android `LibraryDestinationContent` under the
/// phone Browse header): the library picker with its count, the Wide and
/// Posters layouts, sort and filter, library status, and the admitted order.
struct LibraryScreen: View {
    let store: BrowseStore
    let navigator: any BrowseNavigator
    @State private var sheet: LibrarySheet?
    @State private var browser: CatalogBrowser?
    @State private var personalLayout: BrowseLayout?
    @Environment(\.scenePhase) private var phase

    enum LibrarySheet: String, Identifiable {
        case chooser, editor, status, personalStatus
        var id: String { rawValue }
    }

    var body: some View {
        let model = store.library
        let current = browser.flatMap { $0.current ? $0 : nil }
        let folder = current?.selected
        VStack(spacing: 0) {
            LibraryHeader(model: model, browser: current, personalLayout: $personalLayout) { sheet = $0 }
            if let folder, let current {
                PersonalLibraryContent(browser: current, layout: personalLayout ?? model.layout,
                                       canPlay: store.catalogPlayer?.acceptsCatalogStart == true)
                    .id(folder.id)
            } else if model.libraries.isEmpty, current?.personalLibraries.isEmpty == false {
                BrowseStatusBand(title: "Choose a library").padding(16)
                Spacer(minLength: 0)
            } else {
                LibraryContent(store: store, navigator: navigator)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(BrowsePalette.canvas)
        .connectionsPresentation(.browse(.libraries))
        .overlay { if folder != nil && phase != .active { Color.black.ignoresSafeArea() } }
        .task(id: store.bindingRevision) { await model.loadIfNeeded() }
        .task(id: store.features?.session?.generation) {
            if let browser, browser.current {
                await browser.watch()
                return
            }
            browser?.close()
            let caller = navigator.caller
            guard let features = store.features, let session = features.session else {
                browser = nil
                return
            }
            let next = features.libraryBrowser { [weak store] in
                store?.authority == session.scope.authority && navigator.caller == caller &&
                    store?.catalogPlayer?.presented != true
            }
            browser = next
            await next?.watch()
        }
        .onDisappear {
            if browser?.screen.playback == nil { browser?.close() }
        }
        .fullScreenCover(isPresented: Binding(get: { current?.screen.playback != nil }, set: { _ in })) {
            if let current { PersonalPlayback(browser: current, phase: phase) }
        }
        .sheet(item: $sheet, onDismiss: {
            // Dismissing the editor without Apply drops the draft (Android Cancel).
            if model.controls.draftDiffers { Task { await model.cancelDraft() } }
        }) { sheet in
            switch sheet {
            case .chooser: LibraryChooserSheet(model: model, browser: current)
            case .editor: LibraryQueryEditor(model: model)
            case .status: LibraryStatusSheet(model: model, recovery: store.recovery)
            case .personalStatus:
                if let browser {
                    LibraryStatusSheet(model: model, recovery: nil, browser: browser)
                } else {
                    Text("The server could not confirm access to this library.")
                }
            }
        }
    }
}

/// The Browse header: library and count, layouts, sort and filter, status.
struct LibraryHeader: View {
    let model: LibraryBrowseModel
    let browser: CatalogBrowser?
    @Binding var personalLayout: BrowseLayout?
    let show: @MainActor (LibraryScreen.LibrarySheet) -> Void

    var body: some View {
        let folder = browser?.selected
        let name = folder?.name ?? model.selectedLibrary?.name
        let needsSelection = folder == nil && model.libraries.isEmpty && browser?.personalLibraries.isEmpty == false
        let subtitle = needsSelection ? "" : (folder == nil ? model.countLabel : LibraryTypeChoice.personal.rawValue)
        let active = folder == nil ? model.layout : (personalLayout ?? model.layout)
        HStack(spacing: 0) {
            Button { show(.chooser) } label: {
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 6) {
                        Text(name ?? "Choose library")
                            .font(.headline)
                            .foregroundStyle(BrowsePalette.text)
                            .lineLimit(1)
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(BrowsePalette.muted)
                    }
                    Text(subtitle)
                        .font(.caption2)
                        .foregroundStyle(BrowsePalette.muted)
                        .lineLimit(1)
                }
                .padding(.horizontal, 16)
                .frame(minHeight: 48, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(model.libraries.isEmpty && browser?.personalLibraries.isEmpty != false)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(name.map { "Choose library: \($0)" } ?? "Choose library")
            .accessibilityValue(subtitle)
            .accessibilityAddTraits(.isButton)
            Spacer(minLength: 8)
            if !needsSelection {
                ForEach(BrowseLayout.allCases, id: \.self) { layout in
                    BrowseIconButton(symbol: layout.symbol, label: "\(layout.label) layout",
                                     selected: active == layout) {
                        if folder != nil { personalLayout = layout }
                        else { model.setLayout(layout) }
                    }
                }
                if folder == nil {
                    BrowseIconButton(symbol: "line.3.horizontal.decrease", label: "Sort and filter",
                                     badge: model.controls.applied.activeFilterCount,
                                     enabled: model.selectedLibrary != nil, value: model.accessibleSummary) { show(.editor) }
                }
                BrowseIconButton(symbol: "info.circle", label: "Library status",
                                 enabled: folder == nil ? model.phase != .unbound : browser?.screen.page != nil) {
                    show(folder == nil ? .status : .personalStatus)
                }
                    .padding(.trailing, 4)
            }
        }
        .frame(minHeight: 52)
        .background(BrowsePalette.canvas)
        .overlay(alignment: .bottom) { BrowseRule() }
    }
}

/// What the Libraries destination shows below its header, by state.
struct LibraryContent: View {
    let store: BrowseStore
    let navigator: any BrowseNavigator

    /// Play from a library card through the injected player owner, resolved
    /// against the order on screen; nil without a player (cards say so).
    private var playAction: (@MainActor (BrowseCard) -> Void)? {
        guard let launcher = store.playback else { return nil }
        let model = store.library
        let navigator = self.navigator
        return { card in
            let caller = navigator.caller
            guard let route = model.route(forCard: card.key) else { return }
            Task { await launcher.play(BrowsePlayRequest(route: route, hint: .play, source: .libraryGrid), caller: caller) }
        }
    }

    var body: some View {
        let model = store.library
        switch model.phase {
        case .unbound:
            band(BrowseStatusBand(title: "Browse is unavailable until the protected connection is ready"))
        case .loading:
            band(BrowseStatusBand(title: "Loading libraries", loading: true))
        case .failed(let message):
            band(BrowseStatusBand(title: "Libraries could not be loaded", message: message, tone: .error,
                                  action: BrowseBandAction(label: "Retry", symbol: "arrow.clockwise") {
                                      Task { await model.load() }
                                  }))
        case .ready:
            if model.libraries.isEmpty {
                band(BrowseStatusBand(title: "No permitted libraries are available"))
            } else if let library = model.selectedLibrary {
                results(model, library)
            } else {
                band(BrowseStatusBand(title: "Choose a library"))
            }
        }
    }

    @ViewBuilder
    private func results(_ model: LibraryBrowseModel, _ library: BrowseLibrary) -> some View {
        if let page = model.currentPage, let key = model.viewportKey {
            if page.counts.total == 0 || page.cards.isEmpty && page.counts.matched > 0 {
                let copy = model.status.copy
                band(BrowseStatusBand(title: copy.title, message: copy.detail,
                                      tone: copy.isRecoverableError ? .error : copy.isStale ? .stale : .neutral,
                                      action: BrowseBandAction(label: "Retry sync", symbol: "arrow.clockwise") {
                                          Task { await model.retrySync() }
                                      }))
            } else if page.counts.matched == 0 {
                band(BrowseStatusBand(title: "No \(library.kind.label.lowercased()) match the applied filters in \(library.name)"))
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    Text(model.appliedSummary)
                        .font(.caption)
                        .foregroundStyle(BrowsePalette.muted)
                        .lineLimit(2)
                        .padding(.horizontal, 16)
                        .padding(.top, 8)
                        .accessibilityLabel(model.accessibleSummary)
                    LibraryGrid(cards: page.cards, layout: model.layout, images: store.images,
                                viewportKey: key, viewports: store.viewports, canExplore: { card in
                        guard let route = card.route, model.viewportKey == key else { return false }
                        return model.route(forCard: card.key) == route
                    }, onPlay: playAction) { (card: BrowseCard) in
                        let caller = navigator.caller
                        guard let route = model.route(forCard: card.key) else { return }
                        navigator.openDetail(route, title: card.title, caller: caller,
                                             leaving: store.anchor(for: .libraries))
                    }
                    .id(key)
                }
            }
        } else if model.controls.loading {
            band(BrowseStatusBand(title: "Updating Browse…", loading: true))
        } else {
            band(BrowseStatusBand(title: model.controls.error ?? "Browse results not ready",
                                  tone: model.controls.error == nil ? .neutral : .error,
                                  action: BrowseBandAction(label: "Retry", symbol: "arrow.clockwise") {
                                      Task { await model.retryQuery() }
                                  }))
        }
    }

    private func band(_ band: BrowseStatusBand) -> some View {
        VStack(spacing: 0) {
            band
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16)
        .padding(.top, 12)
    }
}

/// The admitted order as a lazy grid. Its scroll position is recorded per
/// library, query and layout; returning restores the same item (its index
/// when the item is gone).
struct LibraryGrid: View {
    let cards: [BrowseCard]
    let layout: BrowseLayout
    let images: any BrowseImageSource
    let viewportKey: String
    let viewports: BrowseViewportRetention
    let canOpen: (BrowseCard) -> Bool
    let canPlay: (BrowseCard) -> Bool
    let canExplore: (@MainActor (BrowseCard) -> Bool)?
    let onPlay: (@MainActor (BrowseCard) -> Void)?
    let onOpen: @MainActor (BrowseCard) -> Void
    private let restoreTarget: String?
    @State private var scrolledID: String?

    init(cards: [BrowseCard], layout: BrowseLayout, images: any BrowseImageSource, viewportKey: String,
         viewports: BrowseViewportRetention,
         canOpen: @escaping (BrowseCard) -> Bool = { $0.route != nil },
         canPlay: @escaping (BrowseCard) -> Bool = { $0.route != nil },
         canExplore: (@MainActor (BrowseCard) -> Bool)? = nil,
         onPlay: (@MainActor (BrowseCard) -> Void)? = nil,
         onOpen: @escaping @MainActor (BrowseCard) -> Void) {
        self.cards = cards
        self.layout = layout
        self.images = images
        self.viewportKey = viewportKey
        self.viewports = viewports
        self.canOpen = canOpen
        self.canPlay = canPlay
        self.canExplore = canExplore
        self.onPlay = onPlay
        self.onOpen = onOpen
        let target = viewports.viewport(for: viewportKey)?.target(in: cards.map(\.key))
        restoreTarget = target
        _scrolledID = State(initialValue: target)
    }

    @Environment(\.dynamicTypeSize) private var type

    // Give the title room on both faces of the poster, just as Home does.
    static func posterWidths(for type: DynamicTypeSize) -> ClosedRange<CGFloat> {
        type.isAccessibilitySize ? 208...248 : 104...200
    }

    private var columns: [GridItem] {
        switch layout {
        case .posters:
            let widths = Self.posterWidths(for: type)
            return [GridItem(.adaptive(minimum: widths.lowerBound, maximum: widths.upperBound),
                             spacing: 12, alignment: .top)]
        case .wide: return [GridItem(.adaptive(minimum: 300), spacing: 16, alignment: .top)]
        }
    }

    var body: some View {
        ScrollViewReader { proxy in
            PageScrollView(proxy) {
                LazyVGrid(columns: columns, alignment: .leading, spacing: 16) {
                    ForEach(cards) { card in
                        cell(card).id(card.key)
                    }
                }
                .scrollTargetLayout()
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
            .scrollPosition(id: $scrolledID, anchor: .top)
            .onChange(of: scrolledID) { _, id in record(id) }
            .onAppear {
                if let restoreTarget { proxy.scrollTo(restoreTarget, anchor: .top) }
            }
        }
    }

    @ViewBuilder
    private func cell(_ card: BrowseCard) -> some View {
        switch layout {
        case .posters: posterCell(card)
        case .wide: wideCell(card)
        }
    }

    @ViewBuilder
    private func posterCell(_ card: BrowseCard) -> some View {
        let front = BrowsePosterCard(card: card, images: images, open: openAction(card))
        if let admitted = exploreAction(card) {
            front.modifier(TurnablePoster(title: card.title, target: card.route, route: .browse(.libraries),
                                          details: openAction(card), cover: card.poster,
                                          backdrop: card.backdrop, admitted: admitted))
        } else {
            front
        }
    }

    private func wideCell(_ card: BrowseCard) -> BrowseWideCard {
        BrowseWideCard(card: card, images: images, open: openAction(card), play: playAction(card),
                       canExplore: exploreAction(card))
    }

    /// Recheck the exact occurrence when the user acts on the reverse.
    private func exploreAction(_ card: BrowseCard) -> (@MainActor () -> Bool)? {
        guard canOpen(card), let canExplore else { return nil }
        return { canExplore(card) }
    }

    /// The card's Play, when a player owner is injected and the card opens details.
    private func playAction(_ card: BrowseCard) -> (@MainActor () -> Void)? {
        guard canPlay(card), let onPlay else { return nil }
        return { onPlay(card) }
    }

    /// The card's open action, or nil when it has no detail route.
    private func openAction(_ card: BrowseCard) -> (@MainActor () -> Void)? {
        guard canOpen(card) else { return nil }
        let onOpen = self.onOpen
        return { onOpen(card) }
    }

    private func record(_ id: String?) {
        guard let id, let index = cards.firstIndex(where: { $0.key == id }) else { return }
        viewports.record(BrowseViewport(item: id, index: index), for: viewportKey)
    }
}

/// The permitted libraries; choosing one selects its kind.
struct LibraryChooserSheet: View {
    let model: LibraryBrowseModel
    let browser: CatalogBrowser?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let choices = LibraryChoice.choices(model.libraries, browser: browser)
        let activeID = browser?.selected?.id ?? model.selectedLibrary?.id.value
        NavigationStack {
            List {
                if choices.isEmpty {
                    Text("No permitted libraries are available.")
                        .foregroundStyle(BrowsePalette.muted)
                        .listRowBackground(Color.clear)
                }
                ForEach(choices) { library in
                    let chosen = library.id == activeID
                    Button {
                        if !chosen { Task { await library.select(in: model, browser: browser) } }
                        dismiss()
                    } label: {
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(library.name)
                                    .foregroundStyle(chosen ? BrowsePalette.accent : BrowsePalette.text)
                                if library.name.caseInsensitiveCompare(library.kind.rawValue) != .orderedSame {
                                    Text(library.kind.rawValue)
                                        .font(.caption)
                                        .foregroundStyle(BrowsePalette.muted)
                                }
                            }
                            Spacer()
                            if chosen {
                                Image(systemName: "checkmark").foregroundStyle(BrowsePalette.accent)
                            }
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(Color.clear)
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(chosen ? [.isButton, .isSelected] : .isButton)
                }
            }
            .listStyle(.plain)
            .listBackToTop()
            .scrollContentBackground(.hidden)
            .background(BrowsePalette.canvas)
            .navigationTitle("Choose library")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("Close")
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

/// Cache freshness and recovery for the selected library (LIB-10, LIB-11).
struct LibraryStatusSheet: View {
    let model: LibraryBrowseModel
    let recovery: (any BrowseRecoveryActions)?
    var browser: CatalogBrowser? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var working = false

    var body: some View {
        let copy = model.status.copy
        let library = model.selectedLibrary
        NavigationStack {
            List {
                if let browser {
                    if let selected = browser.selected {
                        Section {
                            LabeledContent("Library", value: selected.name).listRowBackground(Color.clear)
                            LabeledContent("Type", value: LibraryTypeChoice.personal.rawValue).listRowBackground(Color.clear)
                            actionRow("Refresh", symbol: "arrow.clockwise") {
                                await browser.act(.refresh, shown: browser.screen.visit)
                            }
                        }
                    } else {
                        Text("The server could not confirm access to this library.")
                    }
                } else {
                    Section {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(copy.title)
                                .font(.headline)
                                .foregroundStyle(copy.isRecoverableError ? BrowsePalette.error
                                                 : copy.isStale ? BrowsePalette.warning : BrowsePalette.text)
                            Text(copy.detail)
                                .font(.subheadline)
                                .foregroundStyle(BrowsePalette.muted)
                        }
                        .accessibilityElement(children: .combine)
                        .listRowBackground(Color.clear)
                        if let library {
                            LabeledContent("Library", value: library.name).listRowBackground(Color.clear)
                            LabeledContent("Browse", value: model.countLabel).listRowBackground(Color.clear)
                        }
                        if let error = model.listError {
                            Text(error).foregroundStyle(BrowsePalette.error).listRowBackground(Color.clear)
                        }
                    }
                    Section("Recovery") {
                        actionRow("Retry sync", symbol: "arrow.clockwise") { await model.retrySync() }
                        ForEach(recovery?.actions(for: library) ?? [], id: \.self) { action in
                            actionRow(action.label, symbol: action.symbol) {
                                await recovery?.perform(action, library: library)
                            }
                        }
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(BrowsePalette.canvas)
            .navigationTitle("Library status")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("Close")
                }
            }
        }
        .presentationDetents([.medium, .large])
    }

    private func actionRow(_ label: String, symbol: String, perform: @escaping @MainActor () async -> Void) -> some View {
        Button {
            working = true
            Task {
                await perform()
                working = false
            }
        } label: {
            Label(label, systemImage: symbol)
                .foregroundStyle(BrowsePalette.text)
        }
        .disabled(working)
        .listRowBackground(Color.clear)
    }
}
