import SwiftUI

/// Hold on to the presentation of the last admitted row just long enough
/// to slide it shut. Each action still has its original, revocable ticket.
struct CreditFace {
    let source: DetailCreditSource
    let result: DetailCredits.Result
    let profile: MediaConnections.Profile?
    let posters: [BrowseDetailRoute: ConnectionEntry]
    let credits: DetailCredits

    @MainActor
    init(_ source: DetailCreditSource, _ result: DetailCredits.Result, _ credits: DetailCredits) {
        self.source = source
        self.result = result
        self.credits = credits
        profile = credits.profile(source)
        var links = [BrowseDetailRoute: ConnectionEntry]()
        if case .matches(let matches) = result {
            for film in matches.films { links[film.id] = credits.poster(film, for: source) }
        }
        posters = links
    }

    var loading: Bool {
        if case .loading = result { return true }
        return false
    }
}

/// The page and the clip use the same height on every frame. Neither
/// the covers nor the text interpolate between two different layouts.
struct CreditDrawer: ViewModifier {
    let height: CGFloat?
    let lift: CGFloat

    struct Travel {
        let began: Date
        let from: CGFloat
        let to: CGFloat
        let duration: TimeInterval

        init?(from: CGFloat?, to: CGFloat, now: Date, reduced: Bool) {
            guard let from, from != to, !reduced else { return nil }
            self.from = from
            self.to = to
            began = now
            duration = to == 0 ? 0.18 : (from == 0 ? 0.24 : 0.17)
        }

        func height(at now: Date) -> CGFloat {
            let t = CGFloat(min(1, max(0, now.timeIntervalSince(began) / duration)))
            if t >= 1 { return to }
            let amount = to == 0 ? t * t * (3 - 2 * t) : 1 - pow(1 - t, 3)
            return from + (to - from) * amount
        }
    }

    func body(content: Content) -> some View {
        content
            .fixedSize(horizontal: false, vertical: true)
            .offset(y: -lift)
            .frame(height: height, alignment: .top)
            .padding(.horizontal, 16)
            .clipped()
            .contentShape(.interaction, Rectangle())
            .overlay(alignment: .top) {
                if lift > 0 && height != 0 {
                    CreditGlass.edge
                }
            }
            .overlay(alignment: .bottom) {
                if lift > 0 && height != 0 {
                    CreditGlass.foot
                }
            }
            .padding(.horizontal, -16)
    }
}

/// Keep a stable place below each portrait rail. Cancel travel on Back or
/// loss of access. Retarget from the visible edge when the viewer taps again.
struct CreditSlot<Body: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduced
    let face: CreditFace?
    var gap: CGFloat = 0
    @ViewBuilder let row: (CreditFace, Bool) -> Body
    @State private var last: CreditFace?
    @State private var target: CGFloat?
    @State private var travel: CreditDrawer.Travel?

    private struct Measurement: Equatable {
        let key: DetailCreditSource.Key?
        let loading: Bool
        let reduced: Bool
        let height: CGFloat
    }

    var body: some View {
        TimelineView(.animation(paused: travel == nil)) { tick in
            let instant = reduced || face?.source.reveal != nil || face?.source.relatedReturn != nil
            let height = instant ? nil : travel?.height(at: tick.date) ?? target
            let full = max(travel?.from ?? 0, target ?? 0, 1)
            let lift = instant || travel == nil ? 0 : 12 * max(0, 1 - (height ?? 0) / full)
            VStack(spacing: 0) {
                if let visible = face ?? (instant ? nil : last), visible.source.titleCurrent {
                    let settled = travel == nil && face?.source.key == last?.source.key
                        && face?.loading == last?.loading
                    row(visible, settled)
                }
            }
            .allowsHitTesting(face != nil)
            .accessibilityHidden(face == nil)
            .onGeometryChange(for: Measurement.self) { proxy in
                Measurement(key: face?.source.key, loading: face?.loading == true,
                            reduced: reduced, height: proxy.size.height)
            } action: { measured in
                guard face?.source.key == measured.key else { return }
                if let face {
                    let source = face.source
                    last = face
                    // Wait for a replacement in the same row at its old height.
                    let end = measured.loading ? max(target ?? 0, measured.height) : measured.height
                    move(to: end, immediately: source.key.revision == nil || source.reveal != nil
                         || source.relatedReturn != nil)
                } else {
                    move(to: 0, immediately: last?.source.titleCurrent != true)
                }
            }
            .modifier(CreditDrawer(height: height, lift: lift))
            // The gap belongs to the drawer. Keep it while retracting
            // instead of dropping the panel against the names on tap.
            .padding(.top, min(gap, height ?? (face == nil ? 0 : gap)))
            .onChange(of: height == target && travel != nil) { _, done in
                if done {
                    travel = nil
                    if face == nil { last = nil }
                }
            }
        }
    }

    private func move(to end: CGFloat, immediately: Bool) {
        let now = Date()
        let visible = travel?.height(at: now) ?? target
        travel = CreditDrawer.Travel(from: visible, to: end, now: now, reduced: reduced || immediately)
        target = end
        if travel == nil && face == nil { last = nil }
    }
}

/// The credit and its titles continue directly below the selected portrait.
struct DetailCreditRow: View {
    @Environment(\.dynamicTypeSize) private var type
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AccessibilityFocusState private var spoken: BrowseDetailRoute?
    @ScaledMetric(relativeTo: .body) private var posterWidth: CGFloat = 137
    let face: CreditFace
    private var source: DetailCreditSource { face.source }
    private var result: DetailCredits.Result { face.result }
    let images: any BrowseImageSource
    let page: ScrollViewProxy
    let viewport: CGSize
    var detailImages: (any DetailImageSource)? = nil
    var work: String? = nil
    var settled = true
    @State private var headingHeight: CGFloat = 46
    @State private var alignedRevision: UUID?
    @ScaledMetric(relativeTo: .headline) private var titleHeight: CGFloat = 24
    @ScaledMetric(relativeTo: .body) private var portraitHeight: CGFloat = 144
    private static let inset: CGFloat = 16

    // scrollTo aligns the same point in the label and in the viewport.
    // Leave the compact title and a small reading gap above the evidence.
    private var clearance: CGFloat {
        // The portrait, name and role grow with Dynamic Type. Keep room
        // for both the selected person and the first title on small screens.
        let limit = viewport.height * (type.isAccessibilitySize ? 0.37 : 0.24)
        let space = portraitHeight + DetailRailView.creditGap + Self.inset
        return max(44, titleHeight) + 12 + (selected ? min(space, limit) : 0)
    }

    private var anchor: UnitPoint {
        UnitPoint(x: 0.5, y: min(1, clearance / max(1, viewport.height - headingHeight)))
    }

    private var short: Bool { viewport.height < 450 && viewport.width >= 520 }

    private struct Heading: Hashable { let revision: UUID? }
    private struct More: Hashable { let revision: UUID? }
    @AccessibilityFocusState private var seeAllFocused: Bool
    private var headingID: Heading { Heading(revision: source.key.revision) }
    private var selected: Bool { source.key.person != nil }
    private var selectedPage: DetailCreditSource.Key? {
        if face.loading || !selected || alignedRevision == source.key.revision { return nil }
        return settled ? source.key : nil
    }

    var body: some View {
        let following = selected && !settled && !reduceMotion && alignedRevision != source.key.revision
            && source.reveal == nil && source.relatedReturn == nil
        let minimum = clearance
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 0) {
                heading
                if let person = face.profile, let credit = source.selectedCredit {
                    ConnectionAbout(name: credit.title, profile: person, features: source.entry.features,
                                    session: source.entry.session, current: { source.current },
                                    credit: credit, images: detailImages, work: work)
                        .id(source.key.revision)
                }
            }
            .id(headingID)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { headingHeight = $0 }
            // A suggestion above Cast can retract at the same time. Keep
            // the selected portrait out from under the navigation bar.
            .onGeometryChange(for: CGFloat?.self) { proxy in
                guard following else { return nil }
                let top = proxy.frame(in: .scrollView).minY
                return top < minimum ? top : nil
            } action: { top in
                guard top != nil, source.current else { return }
                page.scrollTo(headingID, anchor: anchor)
            }
            switch result {
            case .loading:
                ProgressView("Finding other titles")
                    .controlSize(.small)
                    .frame(minHeight: 44)
            case .failed:
                VStack(alignment: .leading, spacing: 2) {
                    Text("Couldn’t load these credits.").foregroundStyle(DetailPalette.muted)
                    Button("Try again") { source.choose(source.key.person) }
                        .foregroundStyle(DetailPalette.accent)
                        .frame(minHeight: 44)
                }
            case .empty:
                Text("No other titles in your library.")
                    .foregroundStyle(DetailPalette.muted)
            case .matches(let row):
                films(row)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, Self.inset)
        .background { CreditGlass().padding(.horizontal, -16) }
        .onChange(of: selectedPage, initial: true) { _, selection in
            guard let selection, source.current else { return }
            alignedRevision = selection.revision
            guard source.reveal == nil, source.relatedReturn == nil else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) {
                page.scrollTo(headingID, anchor: anchor)
            }
        }
    }

    private var heading: some View {
        let lead: String
        let title: String
        if case .matches(let row) = result {
            lead = row.lead
            title = row.title
        } else {
            lead = "More credits for"
            title = source.personName ?? ""
        }
        return HStack(alignment: .top, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                if case .matches(let row) = result, let team = row.team {
                    Text("In common").font(.subheadline.weight(.semibold)).foregroundStyle(DetailPalette.accent)
                    ConnectionFacts(block: team, primary: true, showScope: false)
                } else {
                    Text(lead).font(.subheadline.weight(.semibold)).foregroundStyle(DetailPalette.accent)
                    Text(title).font(.title3.weight(.semibold))
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            if selected {
                Button {
                    source.choose(nil)
                } label: {
                    Image(systemName: "xmark")
                        .font(.body.weight(.semibold))
                        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
                        .frame(width: 32, height: 32)
                        .background(.white.opacity(0.07), in: Circle())
                        .overlay { Circle().strokeBorder(.white.opacity(0.24), lineWidth: 1) }
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear selected credit")
            }
        }
    }

    @ViewBuilder
    private func films(_ row: DetailMatches) -> some View {
        let posterSlots = row.all != nil || row.films.contains { $0.route.kind != .episode }
        if row.all == nil && row.films.count <= 2 && !type.isAccessibilitySize {
            compactFilms(row)
        } else {
            ScrollViewReader { proxy in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(alignment: .top, spacing: 14) {
                        ForEach(row.films) { film in
                            if let entry = face.posters[film.id] {
                                if short && !type.isAccessibilitySize {
                                    filmCell(film, entry: entry, sideBySide: true)
                                        .frame(width: min(350, max(260, (viewport.width - 46) / 2)))
                                        .frame(minHeight: row.all != nil ? 138 : nil)
                                        .id(film.id)
                                } else {
                                    filmCell(film, entry: entry, sideBySide: false, posterSlot: posterSlots)
                                        .frame(width: min(208, posterWidth))
                                        .id(film.id)
                                }
                            }
                        }
                        if row.all != nil {
                            let wide = short && !type.isAccessibilitySize
                            let width = wide ? 122 : min(208, posterWidth)
                            BrowseSeeAll(title: "Credits for \(row.title)", tile: true) {
                                face.credits.showAll(source)
                            }
                            .padding(.horizontal, 6)
                            .frame(width: width, height: wide ? 138 : width * 1.5)
                            .background(DetailPalette.text.opacity(0.045), in: RoundedRectangle(cornerRadius: 6))
                            .overlay { RoundedRectangle(cornerRadius: 6).stroke(DetailPalette.accent.opacity(0.4)).allowsHitTesting(false) }
                            .id(More(revision: source.key.revision))
                            .accessibilityIdentifier("credits-see-all")
                            .accessibilityFocused($seeAllFocused)
                        }
                    }
                    .scrollTargetLayout()
                }
                .fixedSize(horizontal: false, vertical: true)
                .scrollTargetBehavior(.viewAligned)
                .onAppear { restore(row, horizontal: proxy) }
            }
        }
    }

    // With one or two results keep both titles readable on the same surface.
    // The second poster shares the first one's centre line on a phone.
    private func compactFilms(_ row: DetailMatches) -> some View {
        let wide = viewport.width >= 660 && type <= .xLarge
        let layout = wide ? AnyLayout(HStackLayout(spacing: 18))
            : AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
        return layout {
            ForEach(row.films) { film in
                let secondary = film.id != row.films.first?.id
                if let entry = face.posters[film.id] {
                    if secondary {
                        Rectangle().fill(DetailPalette.muted.opacity(0.24))
                            .frame(width: wide ? 1 : nil, height: wide ? 126 : 1)
                    }
                    filmCell(film, entry: entry, sideBySide: true, secondary: secondary)
                        .padding(.leading, !wide && secondary && film.route.kind != .episode ? 12 : 0)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .id(film.id)
                }
            }
        }
        .onAppear { restore(row, horizontal: nil) }
    }

    private func restore(_ row: DetailMatches, horizontal: ScrollViewProxy?) {
        if source.gridReturn != nil, row.all != nil {
            page.scrollTo(headingID, anchor: anchor)
            horizontal?.scrollTo(More(revision: source.key.revision), anchor: .trailing)
            seeAllFocused = true
            source.restored()
            return
        }
        guard let target = source.reveal,
              let film = row.films.first(where: { $0.id == target }) ?? row.films.first else { return }
        if horizontal == nil && (short || type > .xLarge) {
            page.scrollTo(film.id, anchor: .center)
        } else {
            page.scrollTo(headingID, anchor: anchor)
        }
        horizontal?.scrollTo(film.id, anchor: .center)
        spoken = film.id
        source.restored()
    }

    private func filmCell(_ film: DetailMatches.Film, entry: ConnectionEntry, sideBySide: Bool,
                          secondary: Bool = false, posterSlot: Bool = false) -> some View {
        let details = { @MainActor in source.open(film, using: entry) }
        let layout = sideBySide ? AnyLayout(HStackLayout(spacing: 16))
            : AnyLayout(VStackLayout(alignment: .leading, spacing: 7))
        let label = [film.title, film.subtitle, film.credit ?? ""].filter { !$0.isEmpty }.joined(separator: ", ")
        let still = film.route.kind == .episode && !posterSlot
        let primaryWidth: CGFloat = short ? 92 : min(108, max(84, viewport.width * 0.26))
        let imageWidth = still ? min(144, viewport.width * 0.38) : primaryWidth - (secondary ? 24 : 0)
        return layout {
            Button(action: details) {
                if posterSlot && film.route.kind == .episode {
                    CreditPosterSlot(film: film, images: images)
                        .contentShape(Rectangle())
                } else {
                    Color.clear
                        .aspectRatio(still ? 16 / 9 : 2 / 3, contentMode: .fit)
                        .overlay {
                            BrowseArtwork(key: film.poster, images: images, width: sideBySide ? 120 : 180)
                                .id(film.poster)
                        }
                        .clipShape(RoundedRectangle(cornerRadius: 4))
                        .contentShape(Rectangle())
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel(label)
            .accessibilityHint("Open details")
            .accessibilityFocused($spoken, equals: film.id)
            .modifier(PosterCommands(title: film.title, item: film.route.item, entry: entry,
                                     shape: still ? .landscape : .portrait, details: details,
                                     admitted: { source.current },
                                     explore: { entry.open(film.route, cover: film.poster) }))
            .frame(width: sideBySide ? imageWidth : nil)
            Button(action: details) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(film.title)
                        .font(sideBySide ? .headline : .subheadline.weight(.semibold))
                        .lineLimit(type.isAccessibilitySize || sideBySide ? nil : 3)
                    if !film.subtitle.isEmpty {
                        Text(film.subtitle).font(.caption).foregroundStyle(DetailPalette.muted)
                    }
                    if let credit = film.credit, !credit.isEmpty {
                        Text(credit).font(.caption.weight(.medium)).foregroundStyle(DetailPalette.accent)
                    }
                    if sideBySide {
                        HStack(spacing: 5) {
                            Text("Details")
                            Image(systemName: "chevron.right").font(.caption2.weight(.semibold))
                        }
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DetailPalette.accent)
                        .padding(.top, 5)
                    }
                }
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .topLeading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHidden(true)
        }
    }
}
