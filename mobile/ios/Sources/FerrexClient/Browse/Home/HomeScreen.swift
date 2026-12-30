import SwiftUI
import FerrexDesign
import FerrexPresentationCore

/// The Home destination (Android `HomeDestinationContent`): status bands when
/// Home is not ready, then the server's rows. Continue Watching shows wide
/// cards with progress; other rows are poster rails with See all when the
/// server names a collection.
struct HomeScreen: View {
    let store: BrowseStore
    let model: HomeFeedModel
    let navigator: any BrowseNavigator
    @State private var scrolledRow: String?
    /// The retained viewport was applied to the rows of this binding: until
    /// then the first rows to arrive (after a relaunch) are where it applies,
    /// and scrolling is not recorded over it.
    @State private var restored = false

    init(store: BrowseStore, model: HomeFeedModel, navigator: any BrowseNavigator) {
        self.store = store
        self.model = model
        self.navigator = navigator
    }

    static let viewportKey = "home"

    var body: some View {
        let presentation = model.presentation
        ScrollViewReader { proxy in
            PageScrollView(proxy) {
                LazyVStack(alignment: .leading, spacing: 20) {
                    CatalogDiscoveries(store: store, navigator: navigator, term: nil)
                        .id(store.features?.session?.generation)
                    if presentation.rows.isEmpty {
                        BrowseEmptyState(
                            title: presentation.title, message: presentation.message,
                            tone: presentation.status == .error ? .error : .neutral,
                            loading: presentation.status == .loading || presentation.status == .unbound,
                            action: retryAction(presentation.status))
                        .padding(.horizontal, 16)
                    }
                    ForEach(presentation.rows) { row in
                        HomeRowView(row: row, store: store, model: model, navigator: navigator)
                            .id(row.key)
                    }
                }
                .scrollTargetLayout()
                .padding(.vertical, 12)
            }
            .scrollPosition(id: $scrolledRow, anchor: .top)
            .onChange(of: scrolledRow) { _, key in if restored { record(key) } }
            .onAppear { restore(proxy) }
            .onChange(of: presentation.rows.map(\.key)) { _, keys in
                if keys.isEmpty { restored = false }
                restore(proxy)
            }
            .onChange(of: store.bindingRevision) { _, _ in
                restored = false
                restore(proxy)
            }
            .refreshable { await model.refresh() }
        }
        .background { FerrexGround() }
        .overlay(alignment: .top) {
            if !presentation.rows.isEmpty, presentation.status == .loading {
                ProgressView().padding(8).background(.regularMaterial, in: Circle())
            }
        }
        .ferrexFeedback(feedback)
        .connectionsPresentation(.browse(.home))
        .task(id: model.readRevision) { await model.loadIfNeeded() }
    }

    private var feedback: FerrexFeedback? {
        let home = model.presentation
        guard !home.rows.isEmpty, home.status != .loading, home.status != .unbound,
              home.status == .error || !home.message.isEmpty else { return nil }
        return FerrexFeedback(home.title, home.message, kind: .warningToast,
                              action: FerrexStatusAction("Retry Home") { Task { await model.refresh() } })
    }

    private func retryAction(_ status: HomeStatus) -> BrowseRecoveryAction? {
        guard status != .unbound, status != .loading else { return nil }
        let model = self.model
        return BrowseRecoveryAction(label: "Retry Home", symbol: "arrow.clockwise") { Task { await model.refresh() } }
    }

    private func record(_ key: String?) {
        let keys = model.presentation.rows.map(\.key)
        guard let key, let index = keys.firstIndex(of: key) else { return }
        store.viewports.record(BrowseViewport(item: key, index: index), for: HomeScreen.viewportKey)
    }

    /// Applies the retained viewport once rows exist.
    private func restore(_ proxy: ScrollViewProxy) {
        guard !restored else { return }
        let keys = model.presentation.rows.map(\.key)
        guard !keys.isEmpty else { return }
        restored = true
        guard let target = store.viewports.viewport(for: HomeScreen.viewportKey)?.target(in: keys) else { return }
        scrolledRow = target
        proxy.scrollTo(target, anchor: .top)
    }
}

/// One Home row by kind and state.
struct HomeRowView: View {
    let row: HomeRowPresentation
    let store: BrowseStore
    let model: HomeFeedModel
    let navigator: any BrowseNavigator

    var body: some View {
        let actions = HomeCardActions(row: row.key, store: store, model: model, navigator: navigator)
        VStack(alignment: .leading, spacing: 8) {
            HomeRowHeading(row: row, seeAll: seeAll)
            if row.rail.isEmpty {
                // The server's reason (`unavailable_reason`, its subtitle) for every
                // row kind, as Android's HomeStageStatusBand shows it.
                BrowseEmptyState(
                    title: emptyTitle, message: row.subtitle,
                    tone: row.state == .unavailable ? .error : .neutral,
                    action: retryAction)
                    .padding(.horizontal, 16)
            } else {
                HomeRail(row: row, viewports: store.viewports) { entry in
                    switch entry {
                    case .channel(let channel):
                        HomeChannelCard(card: channel, images: store.images, reads: model.channelCards,
                                        features: store.features, open: openChannel(channel))
                    case .media(let card):
                        Group {
                            if row.kind == .continueWatching {
                                HomeContinueCard(card: card, images: store.images, open: actions.open(card),
                                                 hasPlayer: store.playback != nil, play: actions.play(card),
                                                 canExplore: actions.connections(card))
                            } else {
                                HomePosterCard(card: card, images: store.images, open: actions.open(card))
                                    .modifier(TurnablePoster(title: card.title, target: card.open,
                                                             route: .browse(.home), details: actions.open(card),
                                                             cover: card.poster,
                                                             backdrop: card.backdrop, admitted: actions.connections(card)))
                            }
                        }
                        .onAppear { model.setVisible(true, row: row.key, card: card.key) }
                        .onDisappear { model.setVisible(false, row: row.key, card: card.key) }
                    }
                }
            }
        }
    }

    private func openChannel(_ channel: HomeGuideCard) -> (@MainActor () -> Void)? {
        guard model.canOpenChannel(channel, in: row.key),
              let phone = navigator as? PhoneShellBrowseNavigator, let features = store.features,
              let session = features.session, session.fullAccess else { return nil }
        let caller = phone.caller
        let revision = model.readRevision
        return {
            guard phone.caller == caller, model.readRevision == revision, model.canOpenChannel(channel, in: row.key),
                  features.session == session else { return }
            phone.openChannel(channel.id, guide: features.channelGuide, caller: caller, leaving: store.anchor(for: .home))
        }
    }

    private var retryAction: BrowseRecoveryAction? {
        guard row.state == .unavailable else { return nil }
        let model = self.model
        return BrowseRecoveryAction(label: "Retry Home", symbol: "arrow.clockwise") { Task { await model.refresh() } }
    }

    private var emptyTitle: String {
        switch (row.kind, row.state) {
        case (.continueWatching, .unavailable): "Continue watching unavailable"
        case (.continueWatching, _): "Nothing in progress"
        case (_, .unavailable): "This row is unavailable"
        default: "Nothing in this row"
        }
    }

    private var seeAll: (@MainActor () -> Void)? {
        guard row.kind == .collection, row.collection != nil, row.state != .unavailable else { return nil }
        let key = row.key
        let title = row.title
        let model = self.model
        let store = self.store
        let navigator = self.navigator
        let caller = navigator.caller
        let revision = model.readRevision
        let displayed = row.collection
        return {
            guard navigator.caller == caller, model.readRevision == revision,
                  let collection = model.collection(row: key), collection == displayed else { return }
            navigator.openCollection(collection, title: title, caller: caller, leaving: store.anchor(for: .home))
        }
    }
}

/// A row's title, explanation and See all.
struct HomeRowHeading: View {
    let row: HomeRowPresentation
    let seeAll: (@MainActor () -> Void)?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title)
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(BrowsePalette.text)
                    .accessibilityAddTraits(.isHeader)
                if !row.subtitle.isEmpty && !row.rail.isEmpty {
                    Text(row.subtitle)
                        .font(.caption)
                        .foregroundStyle(BrowsePalette.muted)
                        .lineLimit(2)
                }
            }
            Spacer(minLength: 8)
            if let seeAll {
                BrowseSeeAll(title: row.title, open: seeAll)
            }
        }
        .padding(.horizontal, 16)
    }
}

/// The same Home action can occupy the last place in a film strip.
struct BrowseSeeAll: View {
    let title: String
    var tile = false
    let open: @MainActor () -> Void

    var body: some View {
        Button(action: open) {
            VStack(spacing: 4) {
                Image(systemName: "chevron.right")
                    .font(.body.weight(.semibold))
                    .frame(minWidth: 44, minHeight: 44)
                if tile {
                    Text("See all").font(.subheadline.weight(.semibold))
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .foregroundStyle(BrowsePalette.accent)
            .frame(maxWidth: tile ? .infinity : nil, maxHeight: tile ? .infinity : nil)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("See all")
        .accessibilityHint("Opens \(title)")
    }
}

/// A horizontal rail whose scroll position is retained per row.
struct HomeRail<Cell: View>: View {
    let row: HomeRowPresentation
    let viewports: BrowseViewportRetention
    let items: [HomeRailItem]
    @ViewBuilder let cell: (HomeRailItem) -> Cell
    private let restoreTarget: String?
    @State private var scrolledCard: String?

    init(row: HomeRowPresentation, viewports: BrowseViewportRetention, @ViewBuilder cell: @escaping (HomeRailItem) -> Cell) {
        self.row = row
        self.items = row.rail
        self.viewports = viewports
        self.cell = cell
        let target = viewports.viewport(for: row.viewportKey)?.target(in: row.rail.map(\.id))
        restoreTarget = target
        _scrolledCard = State(initialValue: target)
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 12) {
                    ForEach(items) { entry in
                        cell(entry).id(entry.id)
                    }
                }
                .scrollTargetLayout()
                .padding(.horizontal, 16)
            }
            .scrollPosition(id: $scrolledCard, anchor: .leading)
            .onChange(of: scrolledCard) { _, key in
                guard let key, let index = items.firstIndex(where: { $0.id == key }) else { return }
                viewports.record(BrowseViewport(item: key, index: index), for: row.viewportKey)
            }
            .onAppear {
                if let restoreTarget { proxy.scrollTo(restoreTarget, anchor: .leading) }
            }
        }
    }
}

/// A Continue Watching card: backdrop, title, detail, progress, and Play when
/// a player owner is injected.
struct HomeContinueCard: View {
    let card: HomeCard
    let images: any BrowseImageSource
    let open: (@MainActor () -> Void)?
    let hasPlayer: Bool
    let play: (@MainActor () -> Void)?
    var canExplore: (@MainActor () -> Bool)? = nil
    // A series on Continue Watching can open a specific episode instead.
    private var ownsArtwork: Bool { card.target == HomeTarget(card.item.media) }

    /// Grows with Dynamic Type (to twice its size) so titles keep their lines.
    @ScaledMetric(relativeTo: .subheadline) private var width: CGFloat = 248

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button { open?() } label: {
                VStack(alignment: .leading, spacing: 6) {
                    BrowseArtwork(key: card.backdrop ?? card.poster, images: images, symbol: "play.rectangle",
                                  width: min(width, 496))
                        .aspectRatio(16.0 / 9.0, contentMode: .fit)
                        .overlay(alignment: .bottom) {
                            if let progress = card.progress {
                                GeometryReader { geometry in
                                    Rectangle()
                                        .fill(BrowsePalette.progress)
                                        .frame(width: geometry.size.width * progress, height: 3)
                                }
                                .frame(height: 3)
                                .background(BrowsePalette.canvas.opacity(0.6))
                            }
                        }
                    Text(card.title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(BrowsePalette.text)
                        .lineLimit(1)
                    Text(card.open == nil ? card.subtitle : card.resumeLabel ?? card.subtitle)
                        .font(.caption)
                        .foregroundStyle(BrowsePalette.muted)
                        .lineLimit(2, reservesSpace: true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(open == nil)
            .opacity(card.availability == .unavailable ? 0.55 : 1)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(card.title)
            .accessibilityValue([card.subtitle, card.progressLabel, card.resumeLabel ?? ""]
                .filter { !$0.isEmpty }.joined(separator: ", "))
            .accessibilityHint(card.availability.message ?? "Opens details")
            .accessibilityAddTraits(.isButton)
            .modifier(TurnablePoster(title: card.title, target: canExplore == nil ? nil : card.open,
                                     route: .browse(.home), details: open, shape: .landscape,
                                     cover: ownsArtwork ? card.poster : nil,
                                     backdrop: ownsArtwork ? card.backdrop : nil,
                                     admitted: { canExplore?() == true }))
            if hasPlayer, let label = card.playLabel {
                Button { play?() } label: {
                    Label(label, systemImage: "play.fill")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(BrowsePalette.play)
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(play == nil)
                .opacity(play == nil ? 0 : 1)
                .accessibilityHidden(play == nil)
                .accessibilityLabel("\(label) \(card.title)")
            }
        }
        .frame(width: min(width, 496))
    }
}

/// A poster card in a Home rail.
struct HomePosterCard: View {
    let card: HomeCard
    let images: any BrowseImageSource
    let open: (@MainActor () -> Void)?
    @ScaledMetric(relativeTo: .subheadline) private var width: CGFloat = 124
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        Button { open?() } label: {
            VStack(alignment: .leading, spacing: 6) {
                BrowseArtwork(key: card.poster, images: images)
                    .aspectRatio(2.0 / 3.0, contentMode: .fit)
                Text(card.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(BrowsePalette.text)
                    .lineLimit(2...(type.isAccessibilitySize ? 4 : 2))
                    .multilineTextAlignment(.leading)
                Text(card.subtitle)
                    .font(.caption)
                    .foregroundStyle(BrowsePalette.muted)
                    .lineLimit(1, reservesSpace: true)
            }
            .frame(width: min(width, 248))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(open == nil)
        .opacity(card.availability == .unavailable ? 0.55 : 1)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(card.title)
        .accessibilityValue(card.subtitle)
        .accessibilityHint(card.availability.message ?? "Opens details")
        .accessibilityAddTraits(.isButton)
    }
}
