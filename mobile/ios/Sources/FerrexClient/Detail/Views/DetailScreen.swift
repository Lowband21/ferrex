import SwiftUI
import UIKit
import FerrexDesign
import FerrexPresentationCore

/// Owns one page visit's model and keeps it projected as readiness changes,
/// reading again when its sources report a change made elsewhere.
struct DetailPageHost: View {
    let item: ItemKey
    let environment: DetailEnvironment
    /// Builds the model once per visit: the shell re-creates this view often,
    /// and each model holds two Rust handles.
    @State private var holder = DetailModelHolder()

    init(item: ItemKey, environment: DetailEnvironment) {
        self.item = item
        self.environment = environment
    }

    var body: some View {
        let model = holder.model(item: item, services: environment.services)
        DetailScreen(model: model, images: environment.images)
            .task { await model.load() }
            .onChange(of: environment.services.readiness.readiness) { was, now in
                model.refresh()
                // A source can go or come back while nobody can ask the server.
                if now.networkActions, !was.networkActions { Task { await model.readSource() } }
            }
            .onChange(of: environment.services.changes?.revision) { _, _ in
                Task { await model.load() }
            }
            .onServerReturn { Task { await model.restored() } }
    }
}

/// One visit's model, built on first use.
@MainActor
final class DetailModelHolder {
    private var built: DetailPageModel?

    func model(item: ItemKey, services: DetailServices) -> DetailPageModel {
        if let built { return built }
        let model = DetailPageModel(item: item, services: services)
        built = model
        return model
    }
}

/// A movie, series, season or episode page (Android `PhoneCompactDetail`):
/// artwork, identity, Rust's actions, synopsis, parents, the season picker and
/// episodes, then rails in Rust's section order and a Details disclosure.
struct DetailScreen: View {
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(\.scenePhase) private var scene
    @State private var credits = DetailCredits()
    @State private var compactHeader = false
    @State private var creditLight: (ref: DetailImageRef, image: UIImage)?
    let model: DetailPageModel
    let images: (any DetailImageSource)?
    @State private var storyFor: (shown: DetailShownActions, access: DetailStoryAccess)?
    @State private var picker: PlaceFinder?
    @State private var pendingStart: PlaceFinder?
    @State private var refreshAfterPicker = false
    @State private var placeNotice: String?

    var body: some View {
        Group {
            switch model.phase {
            case .loading:
                DetailStateView(symbol: nil, title: "Loading details", message: nil, retry: nil)
            case .failed(let message):
                DetailStateView(symbol: "exclamationmark.triangle", title: "Details unavailable", message: message) {
                    Task { await model.load() }
                }
            case .ready:
                if let content = model.content {
                    page(content)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .overlay(alignment: .topLeading) {
            if compactHeader, let content = model.content {
                HStack(spacing: 4) {
                    backButton
                    Text(content.title)
                        .font(.headline)
                        .lineLimit(1)
                        .accessibilityHidden(true)
                    Spacer(minLength: 12)
                }
                .background(DetailPalette.canvas.ignoresSafeArea(edges: .top))
            } else {
                backButton
            }
        }
        .ferrexFeedback(feedback)
        .connectionsPresentation(.detail(model.item))
        .task(id: model.storyActions) { await readStoryControls() }
        .fullScreenCover(item: $picker, onDismiss: playChosenPlace) { finder in
            PlaceFinderView(finder: finder) { exit in
                switch exit {
                case .play: pendingStart = finder
                case .reload:
                    refreshAfterPicker = true
                    finder.close()
                case .cancel: finder.close()
                }
                picker = nil
            }
        }
        .background { DetailPalette.canvas.ignoresSafeArea() }
        .foregroundStyle(DetailPalette.text)
    }

    private func readStoryControls() async {
        storyFor = nil
        guard let shown = model.storyActions, let access = await model.detailStory(in: shown) else { return }
        storyFor = (shown, access)
    }

    /// Let the picker finish dismissing before the player takes over
    /// the screen, and recheck the visit and grant at that handoff.
    private func playChosenPlace() {
        if refreshAfterPicker {
            refreshAfterPicker = false
            storyFor = nil
            Task {
                await model.load()
                await readStoryControls()
            }
            return
        }
        guard let finder = pendingStart else { return }
        pendingStart = nil
        if scene != .active || !model.playFromPlace(finder) {
            placeNotice = "This title changed. Check the current resume point before trying again."
        }
        finder.close()
    }

    private var backButton: some View {
        Button { model.back() } label: {
            Image(systemName: "chevron.left")
                .font(.title3.weight(.semibold))
                .foregroundStyle(DetailPalette.text)
                .shadow(color: .black.opacity(0.6), radius: 4)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // Clear of the shell's 16-point leading edge-swipe strip.
        .padding(.leading, 16)
        .accessibilityLabel(model.backLabel)
    }

    private func page(_ content: DetailContent) -> some View {
        let source = content.kind == .missing ? nil : DetailCreditSource(shell, store, item: model.item, rails: model.rails)
        return GeometryReader { frame in
            let viewport = frame.size
            ScrollViewReader { proxy in
                PageScrollView(proxy) {
                    VStack(alignment: .leading, spacing: 0) {
                        if content.hero.backdrop != nil {
                            DetailHeroView(hero: content.hero, title: content.title, images: images,
                                           ratio: max(16 / 9, viewport.width / max(106, viewport.height * 0.36))) { ref, image in
                                creditLight = image.map { (ref: ref, image: $0) }
                            }
                            .padding(.bottom, -48)
                        } else {
                            Color.clear.frame(height: 52)
                        }
                        VStack(alignment: .leading, spacing: 18) {
                            DetailIdentity(content: content, images: images, playsFrom: model.playsFrom,
                                           connections: .detail(model.item), posterWidth: viewport.height < 420 ? 76 : 92)
                                .onGeometryChange(for: Bool.self) { frame in
                                    frame.frame(in: .scrollView).minY < 44
                                } action: { compactHeader = $0 }
                            if content.kind == .missing {
                                missing(content)
                            } else {
                                sections(content, source: source, page: proxy, viewport: viewport)
                            }
                        }
                        .padding(.horizontal, 16)
                        .padding(.bottom, 32)
                    }
                }
                .scrollIndicators(.hidden)
                .sheet(item: creditListing(source)) { listing in
                    if let store, listing.current {
                        DetailCreditGrid(model: listing, images: store.images)
                    }
                }
                .task(id: source?.titleKey) { await credits.readTitle(source) }
                .task(id: source?.key) {
                    if source?.key.person != nil { await credits.read(source) }
                }
            }
        }
    }

    private func creditListing(_ source: DetailCreditSource?) -> Binding<DetailCreditListing?> {
        let listing = credits.grid
        return Binding(get: {
            guard let listing, listing.source.key == source?.key, listing.current else { return nil }
            return listing
        }, set: { next in
            if next == nil { credits.dismiss(listing) }
        })
    }

    @ViewBuilder
    private func sections(_ content: DetailContent, source: DetailCreditSource?,
                          page: ScrollViewProxy, viewport: CGSize) -> some View {
        DetailActionBar(shown: model.actions, tools: storyTools) { action, shown in
            Task { await model.activate(action, in: shown) }
        }
        if let series = model.followSeriesID, let features = store?.features,
           let session = features.session, session.fullAccess {
            SeriesFollowAction(features: features, session: session, item: model.item, series: series)
                .id(session.generation)
        }
        if let summary = model.watchSummary {
            DetailWatchSummaryView(summary: summary)
        }
        if let overview = content.overview, !overview.isEmpty {
            DetailSynopsis(text: overview)
        }
        if !content.parents.isEmpty {
            DetailParentLinks(links: content.parents) { model.openParent($0) }
        }
        if let selector = content.seasons {
            DetailSeasonPicker(selector: selector, actions: model.seasonActions, select: { model.selectSeason($0) }) {
                action, shown in Task { await model.activateSeason(action, in: shown) }
            }
        }
        let rails = shownRails(content)
        let episodeSections = rails.prefix { $0.kind == .seasons || $0.kind == .episodes }
        ForEach(episodeSections) { rail in
            if rail.kind == .episodes {
                VStack(alignment: .leading, spacing: 6) {
                    if content.seasons == nil {
                        DetailSectionTitle(text: rail.title)
                    }
                    DetailEpisodeList(rail: rail, images: images, canLaunch: model.canLaunch,
                                      launchBlocked: model.launchBlocked,
                                      open: { model.open($0, in: rail) }, play: { model.play($0) })
                }
            } else {
                DetailRailView(rail: rail, images: images, canLaunch: model.canLaunch,
                               launchBlocked: model.launchBlocked,
                               open: { model.open($0, in: rail) }, play: { model.play($0) })
            }
        }
        let people = rails.dropFirst(episodeSections.count)
        let credit = source.flatMap { source in
            credits.visible(source).map { CreditFace(source, $0, credits) }
        }
        if !people.isEmpty || credit != nil {
            VStack(alignment: .leading, spacing: 0) {
                if let store, source != nil {
                    CreditSlot(face: source?.section == nil ? credit : nil) { face, settled in
                        DetailCreditRow(face: face, images: store.images, page: page, viewport: viewport,
                                        detailImages: images, work: content.title, settled: settled)
                            .padding(.bottom, people.isEmpty ? 0 : 18)
                    }
                }
                ForEach(people) { rail in
                    let attached = rail.kind == source?.section && credit != nil
                    DetailRailView(rail: rail, images: images, canLaunch: model.canLaunch,
                                   launchBlocked: model.launchBlocked,
                                   open: { model.open($0, in: rail) }, play: { model.play($0) },
                                   creditSource: source, attached: attached)
                        .padding(.top, rail.id == people.first?.id ? 0 : 18)
                        .zIndex(1)
                    if let store, source != nil, rail.card == .profile {
                        CreditSlot(face: attached ? credit : nil, gap: DetailRailView.creditGap) { face, settled in
                            DetailCreditRow(face: face, images: store.images, page: page, viewport: viewport,
                                            detailImages: images, work: content.title, settled: settled)
                        }
                    }
                }
            }
            .background {
                if let creditLight, creditLight.ref == content.hero.backdrop {
                    CreditLight(image: creditLight.image).padding(.horizontal, -16)
                }
            }
        }
        if let source, let store {
            let related = credits.related(source)
            if !related.isEmpty {
                DetailRelatedRow(source: source, credits: credits, items: related, images: store.images,
                                 page: page, viewport: viewport)
            }
        }
        let shown = model.actions
        DetailDisclosure(facts: content.facts, quietRails: quietRails(), recovery: model.recovery) { action in
            Task { await model.activate(action, in: shown) }
        }
    }

    // Never add a second row under Play or borrow the selected season's menu.
    private var storyTools: [DetailMenuTool] {
        guard let storyFor, storyFor.shown == model.storyActions else { return [] }
        var tools: [DetailMenuTool] = []
        if let places = storyFor.access.places {
            tools.append(DetailMenuTool(
                id: "detail-find-place", title: "Find my place", symbol: "photo.on.rectangle.angled",
                hint: "Find where you left off with silent previews.", blocker: model.placeBlocker
            ) {
                placeNotice = nil
                picker = model.findMyPlace(in: storyFor.shown, access: places)
                if picker == nil { placeNotice = "This preview is no longer available. Reopen the title to try again." }
            })
        }
        if storyFor.access.catchUp, let story = model.catchUp, story.shown == storyFor.shown {
            tools.append(DetailMenuTool(
                id: "detail-story-catch-up", title: "Catch me up", symbol: "clock.arrow.circlepath",
                hint: story.hint, blocker: story.blocker
            ) {
                Task { await model.openStory(in: story.shown) }
            })
        }
        return tools
    }

    private var feedback: [FerrexFeedback] {
        guard case .ready = model.phase, let content = model.content else { return [] }
        let shown = model.actions
        var reports: [FerrexFeedback] = []
        if let placeNotice {
            reports.append(FerrexFeedback("Find my place", placeNotice, onDismiss: { self.placeNotice = nil }))
        }
        for action in shown.layout.retries {
            let retry = FerrexStatusAction(action.label.en) { Task { await model.activate(action, in: shown) } }
            let title = action.kind == .retryWatchWrite ? "Watch change not confirmed" : "Watch state unavailable"
            reports.append(FerrexFeedback(title, action.disabledReason,
                                          kind: action.kind == .retryWatchWrite ? .alert : .warningToast, action: action.isEnabled ? retry : nil))
        }
        for notice in content.notices {
            let retry = FerrexStatusAction("Retry") { Task { await model.retryDetails() } }
            reports.append(FerrexFeedback(notice.title, notice.message, kind: .warningToast,
                                          subject: notice.id, action: notice.retriesDetails ? retry : nil))
        }
        if let status = model.status { reports.append(FerrexFeedback(status, kind: .warningToast)) }
        return reports
    }

    @ViewBuilder
    private func missing(_ content: DetailContent) -> some View {
        if let message = content.missingMessage {
            Text(message)
                .font(.body)
                .foregroundStyle(DetailPalette.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
        let shown = model.actions
        HStack(spacing: 20) {
            ForEach(model.recovery, id: \.kind) { action in
                Button(action.label.en) {
                    Task { await model.activate(action, in: shown) }
                }
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(DetailPalette.accent)
                .buttonStyle(.plain)
                .frame(minHeight: 44)
                .disabled(!action.isEnabled)
            }
        }
    }

    /// Rails with cards; on a series page the season picker replaces the
    /// seasons rail (as on Android).
    private func shownRails(_ content: DetailContent) -> [DetailRail] {
        model.rails.filter { rail in
            !rail.items.isEmpty && !(rail.kind == .seasons && content.seasons != nil)
        }
    }

    /// Rails with nothing to show, listed under Details with their reason.
    private func quietRails() -> [DetailRail] {
        model.rails.filter { $0.items.isEmpty }
    }
}

/// The backdrop, fading into the canvas.
struct DetailHeroView: View {
    let hero: DetailHero
    let title: String
    let images: (any DetailImageSource)?
    var ratio: CGFloat = 16 / 9
    var didLoad: ((DetailImageRef, UIImage?) -> Void)? = nil

    var body: some View {
        DetailArtwork(ref: hero.backdrop, label: nil, placeholder: "film", images: images, didLoad: didLoad)
            .frame(maxWidth: .infinity)
            .aspectRatio(ratio, contentMode: .fit)
            .overlay {
                LinearGradient(colors: [DetailPalette.canvas.opacity(0.56), .clear,
                                        DetailPalette.canvas.opacity(0.76), DetailPalette.canvas],
                               startPoint: .top, endPoint: .bottom)
            }
            .accessibilityHidden(true)
    }
}

/// Poster (or an episode's still) beside the title, subtitle, metadata and source.
struct DetailIdentity: View {
    let content: DetailContent
    let images: (any DetailImageSource)?
    var playsFrom: PlaysFrom? = nil
    var connections: ShellRoute? = nil
    @Environment(\.dynamicTypeSize) private var typeSize
    /// Fixed artwork width, as Android's; text grows, the poster does not.
    var posterWidth: CGFloat = 92

    var body: some View {
        // At accessibility text sizes the artwork goes above the identity
        // (Android `stackDetailIdentity`), so the title keeps the full width.
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 14))
            : AnyLayout(HStackLayout(alignment: .top, spacing: 14))
        layout {
            if let poster = content.hero.poster {
                let width = content.hero.posterIsStill ? posterWidth * 1.6 : posterWidth
                DetailArtwork(ref: poster, label: "\(content.title) \(content.hero.posterIsStill ? "still" : "poster")",
                              placeholder: content.hero.posterIsStill ? "tv" : "film", images: images)
                    .frame(width: width, height: content.hero.posterIsStill ? width * 9 / 16 : width * 3 / 2)
                    .clipShape(RoundedRectangle(cornerRadius: 3))
                    .modifier(DetailConnectionsArtwork(route: connections, title: content.title,
                                                       cover: poster.connectionCover,
                                                       backdrop: content.hero.backdrop?.connectionBackdrop))
            }
            VStack(alignment: .leading, spacing: 6) {
                Text(content.title)
                    .font(.title2.weight(.bold))
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                    .modifier(DetailConnectionsArtwork(route: content.hero.poster == nil ? connections : nil,
                                                       title: content.title,
                                                       backdrop: content.hero.backdrop?.connectionBackdrop))
                if let subtitle = content.subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.subheadline)
                        .foregroundStyle(DetailPalette.muted)
                }
                if !content.metadata.isEmpty {
                    metadataLine(content.metadata)
                        .font(.footnote)
                }
                if !content.genres.isEmpty {
                    Text(content.genres.joined(separator: " · "))
                        .font(.footnote)
                        .foregroundStyle(DetailPalette.muted)
                }
                if let source = playsFrom, let words = source.words {
                    sourceLine(words, isAway: source.isAway)
                        .font(.footnote)
                        .foregroundStyle(source.isAway ? DetailPalette.warning : DetailPalette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityLabel(words)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    /// A source that is away has a sign before its words.
    private func sourceLine(_ words: String, isAway: Bool) -> Text {
        let words = Text(verbatim: words)
        return isAway ? Text("\(Image(systemName: "exclamationmark.triangle"))\u{00A0}\(words)") : words
    }

    /// `2024 · 112 min · PG-13 · ★ 7.4`, each fact in its tone.
    private func metadataLine(_ items: [DetailMetadataItem]) -> Text {
        let separator: Text = Text(verbatim: "  ·  ").foregroundStyle(DetailPalette.muted)
        return items.dropFirst().reduce(metadataText(items[0])) { line, item in
            Text("\(line)\(separator)\(metadataText(item))")
        }
    }

    private func metadataText(_ item: DetailMetadataItem) -> Text {
        Text(verbatim: item.label).foregroundStyle(DetailPalette.tone(item.tone))
    }
}

/// Rust's item note (or series counts) with a thin watched-share line.
struct DetailWatchSummaryView: View {
    let summary: DetailWatchSummary

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(summary.message)
                .font(.footnote)
                .foregroundStyle(DetailPalette.tone(summary.tone))
                .fixedSize(horizontal: false, vertical: true)
            if let progress = summary.progress {
                ProgressView(value: min(max(progress, 0), 1))
                    .tint(DetailPalette.progress)
                    .accessibilityHidden(true)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// Loading and load-failure states, with Retry when there is something to retry.
struct DetailStateView: View {
    let symbol: String?
    let title: String
    let message: String?
    let retry: (() -> Void)?

    var body: some View {
        VStack(spacing: 12) {
            if let symbol {
                Image(systemName: symbol)
                    .font(.largeTitle)
                    .foregroundStyle(DetailPalette.muted)
                    .accessibilityHidden(true)
            } else {
                ProgressView()
                    .tint(DetailPalette.muted)
            }
            Text(title)
                .font(.headline)
            if let message, !message.isEmpty {
                Text(message)
                    .font(.subheadline)
                    .foregroundStyle(DetailPalette.muted)
                    .multilineTextAlignment(.center)
            }
            if let retry {
                Button("Retry", action: retry)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DetailPalette.accent)
                    .buttonStyle(.plain)
                    .frame(minHeight: 44)
            }
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .contain)
    }
}
