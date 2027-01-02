import SwiftUI
import FerrexDesign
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
    @State private var scrollGroup: String?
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
            LibraryHeader(model: model, browser: current, personalLayout: $personalLayout,
                          scrollGroup: scrollGroup) { sheet = $0 }
            if let downloads = store.features?.data?.downloads, downloads.visible {
                DownloadsButton(device: downloads)
            }
            if let folder, let current {
                PersonalLibraryContent(browser: current, layout: personalLayout ?? model.layout,
                                       canPlay: store.catalogPlayer?.acceptsCatalogStart == true)
                    .id(folder.id)
            } else if model.libraries.isEmpty, current?.browseLibraries.isEmpty == false {
                BrowseEmptyState(title: "Choose a library").padding(16)
                Spacer(minLength: 0)
            } else {
                LibraryContent(store: store, navigator: navigator)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background { FerrexGround() }
        // The last result must remain visible even if a refresh retired the selected folder.
        .ferrexFeedback(current?.screen.feedback)
        .onPreferenceChange(LibraryScrollGroup.self) { [label = $scrollGroup] in
            label.wrappedValue = $0
        }
        .connectionsPresentation(.browse(.libraries))
        .overlay { if folder?.isPrivate == true && phase != .active { Color.black.ignoresSafeArea() } }
        .task(id: store.bindingRevision) { await model.loadIfNeeded() }
        .task(id: store.features?.session?.generation) {
            let target = store.selectedCatalogTitle
            store.selectedCatalogTitle = nil
            if let browser, browser.current {
                await browser.watch(opening: target, selectRegular: model.libraries.isEmpty)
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
            next?.seriesPlayer = { [weak store] route, file, replay, valid in
                guard let player = store?.catalogPlayer, navigator.caller == caller, valid() else { return false }
                return await player.playCatalogTitle(route, file: file, caller: caller, replay: replay,
                                                     current: { navigator.caller == caller && valid() })
            }
            next?.listeningStore = store
            browser = next
            await next?.watch(opening: target, selectRegular: model.libraries.isEmpty)
        }
        .onDisappear {
            if browser?.screen.playback == nil { browser?.close() }
        }
        .fullScreenCover(isPresented: Binding(get: { current?.screen.playback != nil }, set: { _ in })) {
            if let current { PersonalPlayback(browser: current, phase: phase).restartNotice() }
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
    var scrollGroup: String? = nil
    let show: @MainActor (LibraryScreen.LibrarySheet) -> Void

    var body: some View {
        let folder = browser?.selected
        let name = folder?.name ?? model.selectedLibrary?.name
        let needsSelection = folder == nil && model.libraries.isEmpty && browser?.browseLibraries.isEmpty == false
        let subtitle = needsSelection ? "" : (folder.map { LibraryTypeChoice(folder: $0).rawValue } ?? model.countLabel)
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
            .disabled(model.libraries.isEmpty && browser?.browseLibraries.isEmpty != false)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(name.map { "Choose library: \($0)" } ?? "Choose library")
            .accessibilityValue(subtitle)
            .accessibilityAddTraits(.isButton)
            Spacer(minLength: 8)
                .overlay { LibraryGroupHint(label: folder == nil && !needsSelection ? scrollGroup : nil) }
            if !needsSelection {
                ForEach(BrowseLayout.allCases, id: \.self) { layout in
                    BrowseIconButton(symbol: layout.symbol, label: "\(layout.label) layout",
                                     selected: active == layout) {
                        if folder != nil { personalLayout = layout }
                        else { model.setLayout(layout) }
                    }
                }
                if let browser, let profile = browser.animeProfile(folder?.id ?? model.selectedLibrary?.id.value) {
                    let films = profile.family == "movies"
                    let label = films ? "Anime films" : "Anime orders"
                    BrowseIconButton(symbol: films ? "film" : "list.number", label: folder == nil ? label : "Standard view",
                                     selected: folder != nil, enabled: !browser.screen.busy && browser.screen.playback == nil) {
                        if folder != nil { browser.deselect() }
                        else { Task { await browser.select(profile) } }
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
            empty(BrowseEmptyState(title: "Browse is unavailable until the protected connection is ready"))
        case .loading:
            empty(BrowseEmptyState(title: "Loading libraries", loading: true))
        case .failed(let message):
            empty(BrowseEmptyState(title: "Libraries could not be loaded", message: message, tone: .error,
                                  action: BrowseRecoveryAction(label: "Retry", symbol: "arrow.clockwise") {
                                      Task { await model.retrySync() }
                                  }))
        case .ready:
            if model.libraries.isEmpty {
                empty(BrowseEmptyState(title: "No permitted libraries are available"))
            } else if let library = model.selectedLibrary {
                results(model, library)
            } else {
                empty(BrowseEmptyState(title: "Choose a library"))
            }
        }
    }

    @ViewBuilder
    private func results(_ model: LibraryBrowseModel, _ library: BrowseLibrary) -> some View {
        if let page = model.currentPage, let key = model.viewportKey {
            if page.counts.total == 0 || page.cards.isEmpty && page.counts.matched > 0 {
                let copy = model.status.copy
                empty(BrowseEmptyState(title: copy.title, message: copy.detail,
                                      tone: copy.isRecoverableError ? .error : copy.isStale ? .stale : .neutral,
                                      action: BrowseRecoveryAction(label: "Retry sync", symbol: "arrow.clockwise") {
                                          Task { await model.retrySync() }
                                      }))
            } else if page.counts.matched == 0 {
                empty(BrowseEmptyState(title: "No \(library.kind.label.lowercased()) match the applied filters in \(library.name)"))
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
                                viewportKey: key, viewports: store.viewports, groupIndex: page.groupIndex, canExplore: { card in
                        guard let route = card.route, model.viewportKey == key else { return false }
                        return model.route(forCard: card.key) == route
                    }, onPlay: playAction) { (card: BrowseCard) in
                        let caller = navigator.caller
                        guard let route = model.route(forCard: card.key) else { return }
                        navigator.openDetail(route, title: card.title, caller: caller,
                                             leaving: store.anchor(for: .libraries))
                    }
                    .id([key, page.groupIndex?.requestID ?? ""])
                }
            }
        } else if model.controls.loading {
            empty(BrowseEmptyState(title: "Updating Browse…", loading: true))
        } else {
            empty(BrowseEmptyState(title: model.controls.error ?? "Browse results not ready",
                                  tone: model.controls.error == nil ? .neutral : .error,
                                  action: BrowseRecoveryAction(label: "Retry", symbol: "arrow.clockwise") {
                                      Task { await model.retryQuery() }
                                  }))
        }
    }

    private func empty(_ state: BrowseEmptyState) -> some View {
        state.padding(16).frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The admitted order as a lazy grid. Its scroll position is recorded per
/// library, query and layout; returning restores the same item (its index
/// when the item is gone).
struct LibraryGrid: View {
    enum MusicLayout { case covers, tracks }
    let cards: [BrowseCard]
    let music: MusicLayout?
    let layout: BrowseLayout
    let images: any BrowseImageSource
    let viewportKey: String
    let viewports: BrowseViewportRetention
    let groupIndex: LibraryGroupIndex?
    @State private var cursor: LibraryCursor
    @State private var scrollable = false
    @State private var atEnd = false
    @State private var leadingPosition: Int?
    let canOpen: (BrowseCard) -> Bool
    let canPlay: (BrowseCard) -> Bool
    let canExplore: (@MainActor (BrowseCard) -> Bool)?
    let onPlay: (@MainActor (BrowseCard) -> Void)?
    let onOpen: @MainActor (BrowseCard) -> Void
    private let restoreTarget: String?
    @State private var scrolledID: String?

    init(cards: [BrowseCard], layout: BrowseLayout, images: any BrowseImageSource, viewportKey: String,
         viewports: BrowseViewportRetention, groupIndex: LibraryGroupIndex? = nil,
         music: MusicLayout? = nil, cursor: LibraryCursor = LibraryCursor(),
         canOpen: @escaping (BrowseCard) -> Bool = { $0.route != nil },
         canPlay: @escaping (BrowseCard) -> Bool = { $0.route != nil },
         canExplore: (@MainActor (BrowseCard) -> Bool)? = nil,
         onPlay: (@MainActor (BrowseCard) -> Void)? = nil,
         onOpen: @escaping @MainActor (BrowseCard) -> Void) {
        self.cards = cards
        self.music = music
        self.layout = layout
        self.images = images
        self.viewportKey = viewportKey
        self.viewports = viewports
        self.groupIndex = groupIndex
        _cursor = State(initialValue: cursor)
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
        if music == .tracks { return [GridItem(.flexible())] }
        switch layout {
        case .posters:
            let widths = Self.posterWidths(for: type)
            return [GridItem(.adaptive(minimum: widths.lowerBound, maximum: widths.upperBound),
                             spacing: 12, alignment: .top)]
        case .wide: return [GridItem(.adaptive(minimum: 300), spacing: 16, alignment: .top)]
        }
    }

    var body: some View {
        let hasGroups = groupIndex != nil
        ScrollViewReader { proxy in
            PageScrollView(proxy, shortcutRightInset: hasGroups ? LibraryGripArea.width : 16,
                           willReturnToTop: cursor.resumeScrolling) {
                LazyVGrid(columns: columns, alignment: .leading, spacing: music == .tracks ? 8 : 16) {
                    ForEach(cards) { card in
                        cell(card)
                            .background {
                                if let position = groupIndex?.position(of: card.key) {
                                    GeometryReader { cell in
                                        let viewport = cell.bounds(of: .scrollView) ?? .zero
                                        let visible = viewport.maxY > 0 && viewport.minY < cell.size.height
                                        Color.clear.preference(key: FirstVisibleCard.self, value: visible ? position : nil)
                                    }
                                    .allowsHitTesting(false)
                                }
                            }
                            .id(card.key)
                    }
                }
                .scrollTargetLayout()
                .onPreferenceChange(FirstVisibleCard.self) { [position = $leadingPosition] in
                    position.wrappedValue = $0
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
                .onGeometryChange(for: GridMeasurement.self) { frame in
                    GridMeasurement(frame: frame, enabled: hasGroups)
                } action: { measurement in
                    let wasScrollable = scrollable
                    scrollable = measurement.scrollable
                    atEnd = measurement.atEnd
                    follow(leadingPosition, moving: wasScrollable && scrollable)
                }
            }
            .scrollIndicators(groupIndex == nil ? .automatic : .hidden)
            .scrollPosition(id: $scrolledID, anchor: .top)
            .onChange(of: scrolledID) { _, id in
                if !hasGroups { record(id) }
            }
            .onChange(of: leadingPosition) { previous, position in
                guard let position, cards.indices.contains(position) else { return }
                record(cards[position].key)
                follow(position, moving: previous != nil && scrollable)
            }
            .simultaneousGesture(DragGesture(minimumDistance: 5).onChanged { _ in
                cursor.resumeScrolling()
            }, including: hasGroups ? .all : .subviews)
            .overlay(alignment: .trailing) {
                if let groupIndex, scrollable {
                    LibraryCursorRail(index: groupIndex, cursor: cursor) { target in
                        let start = groupIndex.position(for: target)
                        guard cards.indices.contains(start) else { return }
                        cursor.choose(groupIndex.ordinal(for: target), stop: target)
                        proxy.scrollTo(cards[start].key, anchor: .top)
                        viewports.record(BrowseViewport(item: cards[start].key, index: start), for: viewportKey)
                    }
                }
            }
            .onAppear {
                if let restoreTarget { proxy.scrollTo(restoreTarget, anchor: .top) }
            }
        }
    }

    /// The position binding is not guaranteed to publish a new ID during
    /// accessibility or programmatic movement. Only materialized cards
    /// contribute, and the grid receives a change only at a row boundary.
    private struct FirstVisibleCard: PreferenceKey {
        static let defaultValue: Int? = nil
        static func reduce(value: inout Int?, nextValue: () -> Int?) {
            if let next = nextValue() { value = min(value ?? next, next) }
        }
    }

    private struct GridMeasurement: Equatable {
        let scrollable: Bool
        let atEnd: Bool
        let step: Int

        init(frame: GeometryProxy, enabled: Bool) {
            let viewport = frame.bounds(of: .scrollView) ?? .zero
            // Leave Back to top its existing clearance below the last row.
            scrollable = enabled && viewport.height > 0 && viewport.minY.isFinite
                && frame.size.height > viewport.height
            atEnd = scrollable && viewport.maxY >= frame.size.height - 1
            step = scrollable ? Int(viewport.minY / 12) : 0
        }
    }

    private func follow(_ position: Int?, moving: Bool) {
        guard let groupIndex, let position else { return }
        let ordinal = atEnd ? groupIndex.groups.count - 1 : groupIndex.group(at: position)
        let stop = groupIndex.groups.count == 1 ? (atEnd ? groupIndex.stops - 1 : position) : ordinal
        cursor.follow(ordinal, moving: moving, stop: stop)
    }

    private func sweep(for card: BrowseCard) -> Date? {
        guard let groupIndex, let start = cursor.flash, groupIndex.groups.indices.contains(cursor.active),
              let position = groupIndex.position(of: card.key),
              groupIndex.groups[cursor.active].members.contains(position) else { return nil }
        return start
    }

    @ViewBuilder
    private func cell(_ card: BrowseCard) -> some View {
        if music == .tracks {
            trackRow(card)
        } else {
            switch layout {
            case .posters: posterCell(card)
            case .wide: wideCell(card)
            }
        }
    }

    private func trackRow(_ card: BrowseCard) -> some View {
        HStack(spacing: 12) {
            Button { onOpen(card) } label: {
                HStack(spacing: 12) {
                    if !type.isAccessibilitySize {
                        BrowseArtwork(key: card.poster, images: images, symbol: "music.note", width: 48)
                            .frame(width: 48, height: 48)
                            .clipShape(RoundedRectangle(cornerRadius: 6))
                    }
                    VStack(alignment: .leading, spacing: 3) {
                        Text(card.title)
                            .font(.body.weight(.semibold))
                            .foregroundStyle(BrowsePalette.text)
                        Text(card.subtitle)
                            .font(.subheadline.monospacedDigit())
                            .foregroundStyle(BrowsePalette.muted)
                    }
                    .lineLimit(type.isAccessibilitySize ? nil : 2)
                    .multilineTextAlignment(.leading)
                }
                .frame(maxWidth: .infinity, minHeight: 52, alignment: .leading)
                .contentShape(Rectangle())
            }
            .disabled(!canOpen(card))
            .buttonStyle(.plain)
            .accessibilityHint("Open track details")
            if let play = playAction(card) {
                Button(action: play) {
                    Image(systemName: "play.circle.fill")
                        .font(.title)
                        .frame(minWidth: 44, minHeight: 44)
                }
                .accessibilityLabel("Play \(card.title)")
            }
        }
    }

    @ViewBuilder
    private func posterCell(_ card: BrowseCard) -> some View {
        let front = BrowsePosterCard(card: card, images: images, open: openAction(card),
                                     sweep: sweep(for: card), square: music == .covers)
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
                       canExplore: exploreAction(card), sweep: sweep(for: card))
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
        guard !cursor.expanded, let id, let index = groupIndex?.position(of: id) ?? cards.firstIndex(where: { $0.key == id }) else { return }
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
            .ferrexPageTitle("Choose library")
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
                            LabeledContent("Type", value: LibraryTypeChoice(folder: selected).rawValue).listRowBackground(Color.clear)
                            actionRow("Refresh", symbol: "arrow.clockwise") {
                                await browser.act(.refresh, shown: browser.screen.visit)
                            }
                        }
                    } else {
                        Text("The server could not confirm access to this library.").listRowBackground(Color.clear)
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
            .ferrexFeedback(model.listError.map { FerrexFeedback("Library status", $0, kind: .warningToast) })
            .ferrexPageTitle("Library status")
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
