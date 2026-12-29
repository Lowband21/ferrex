import SwiftUI

/// The credit and its titles continue directly below the selected portrait.
struct DetailCreditRow: View {
    @Environment(\.dynamicTypeSize) private var type
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AccessibilityFocusState private var spoken: BrowseDetailRoute?
    @ScaledMetric(relativeTo: .body) private var posterWidth: CGFloat = 137
    let source: DetailCreditSource
    let credits: DetailCredits
    let result: DetailCredits.Result
    let images: any BrowseImageSource
    let page: ScrollViewProxy
    let viewport: CGSize
    var detailImages: (any DetailImageSource)? = nil
    var work: String? = nil
    @State private var headingHeight: CGFloat = 46
    @ScaledMetric(relativeTo: .headline) private var titleHeight: CGFloat = 24

    // scrollTo aligns the same point in the label and in the viewport.
    // Leave the compact title and a small reading gap above the evidence.
    private var anchor: UnitPoint {
        let portrait = selected ? min(176, viewport.height * 0.24) : 0
        let clearance = max(44, titleHeight) + 12 + portrait
        return UnitPoint(x: 0.5, y: min(1, clearance / max(1, viewport.height - headingHeight)))
    }

    private var short: Bool { viewport.height < 450 && viewport.width >= 520 }

    private enum Anchor { case heading }
    private var selected: Bool { source.key.person != nil }
    private var selectedPage: DetailCreditSource.Key? {
        if case .loading = result { return nil }
        return selected ? source.key : nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 0) {
                heading
                if let person = credits.profile(source), let credit = source.selectedCredit {
                    ConnectionAbout(name: credit.title, profile: person, features: source.entry.features,
                                    session: source.entry.session, current: { source.current },
                                    credit: credit, images: detailImages, work: work)
                        .id(source.key.revision)
                }
            }
            .id(Anchor.heading)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { headingHeight = $0 }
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
        .padding(.vertical, 16)
        .background {
            DetailPalette.raised
                .overlay {
                    LinearGradient(colors: [DetailPalette.accent.opacity(0.12), .clear],
                                   startPoint: .topLeading, endPoint: .bottomTrailing)
                }
                .overlay(alignment: .top) {
                    Rectangle().fill(DetailPalette.accent.opacity(selected ? 0.7 : 0.35)).frame(height: 1)
                }
                .overlay(alignment: .bottom) {
                    Rectangle().fill(DetailPalette.line).frame(height: 1)
                }
                .padding(.horizontal, -16)
        }
        .onChange(of: selectedPage, initial: true) { _, selection in
            guard selection != nil, source.reveal == nil, source.relatedReturn == nil else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.24)) {
                page.scrollTo(Anchor.heading, anchor: anchor)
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
                Button { source.choose(nil) } label: {
                    Image(systemName: "xmark")
                        .font(.body.weight(.semibold))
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
        if row.films.count <= 2 && !type.isAccessibilitySize {
            compactFilms(row)
        } else {
            ScrollViewReader { proxy in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(alignment: .top, spacing: 14) {
                        ForEach(row.films) { film in
                            if let entry = credits.poster(film, for: source) {
                                if short && !type.isAccessibilitySize {
                                    filmCell(film, entry: entry, sideBySide: true)
                                        .frame(width: min(350, max(260, (viewport.width - 46) / 2)))
                                        .id(film.id)
                                } else {
                                    filmCell(film, entry: entry, sideBySide: false)
                                        .frame(width: min(208, posterWidth))
                                        .id(film.id)
                                }
                            }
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
                if let entry = credits.poster(film, for: source) {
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
        guard let target = source.reveal,
              let film = row.films.first(where: { $0.id == target }) ?? row.films.first else { return }
        if horizontal == nil && (short || type > .xLarge) {
            page.scrollTo(film.id, anchor: .center)
        } else {
            page.scrollTo(Anchor.heading, anchor: anchor)
        }
        horizontal?.scrollTo(film.id, anchor: .center)
        spoken = film.id
        source.restored()
    }

    private func filmCell(_ film: DetailMatches.Film, entry: ConnectionEntry, sideBySide: Bool,
                          secondary: Bool = false) -> some View {
        let details = { @MainActor in source.open(film, using: entry) }
        let layout = sideBySide ? AnyLayout(HStackLayout(spacing: 16))
            : AnyLayout(VStackLayout(alignment: .leading, spacing: 7))
        let label = [film.title, film.subtitle, film.credit ?? ""].filter { !$0.isEmpty }.joined(separator: ", ")
        let still = film.route.kind == .episode
        let primaryWidth: CGFloat = short ? 92 : min(108, max(84, viewport.width * 0.26))
        let imageWidth = still ? min(144, viewport.width * 0.38) : primaryWidth - (secondary ? 24 : 0)
        return layout {
            Button(action: details) {
                Color.clear
                    .aspectRatio(still ? 16 / 9 : 2 / 3, contentMode: .fit)
                    .overlay {
                        BrowseArtwork(key: film.poster, images: images, width: sideBySide ? 120 : 180)
                            .id(film.poster)
                    }
                    .clipShape(RoundedRectangle(cornerRadius: 4))
                    .contentShape(Rectangle())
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
