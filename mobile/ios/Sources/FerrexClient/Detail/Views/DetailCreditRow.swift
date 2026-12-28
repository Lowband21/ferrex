import SwiftUI

/// One piece of evidence and its films share the page's existing margins.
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
    @State private var headingHeight: CGFloat = 46
    @ScaledMetric(relativeTo: .headline) private var titleHeight: CGFloat = 24

    // scrollTo aligns the same point in the label and in the viewport.
    // Leave the compact title and a small reading gap above the evidence.
    private var anchor: UnitPoint {
        let clearance = max(44, titleHeight) + 12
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
            heading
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
        .padding(.vertical, 4)
        .onChange(of: selectedPage, initial: true) { _, selection in
            guard selection != nil, source.reveal == nil else { return }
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
                Text(lead).font(.subheadline.weight(.semibold)).foregroundStyle(DetailPalette.accent)
                Text(title).font(.title3.weight(.semibold))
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

    private func films(_ row: DetailMatches) -> some View {
        let single = row.films.count == 1 && !type.isAccessibilitySize
        let pair = row.films.count == 2 && !type.isAccessibilitySize
        return ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 14) {
                    ForEach(row.films) { film in
                        if let entry = credits.poster(film, for: source) {
                            if short && !type.isAccessibilitySize {
                                filmCell(film, entry: entry, sideBySide: true)
                                    .frame(width: min(350, max(260, (viewport.width - 46) / 2)))
                                    .id(film.id)
                            } else if single {
                                filmCell(film, entry: entry, sideBySide: true)
                                    .containerRelativeFrame(.horizontal)
                                    .id(film.id)
                            } else if pair {
                                filmCell(film, entry: entry, sideBySide: false)
                                    .containerRelativeFrame(.horizontal, count: 2, span: 1, spacing: 14)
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
            .frame(maxWidth: pair && !short ? 398 : .infinity, alignment: .leading)
            .scrollTargetBehavior(.viewAligned)
            .onAppear {
                guard let target = source.reveal else { return }
                let film = row.films.first(where: { $0.id == target }) ?? row.films[0]
                page.scrollTo(Anchor.heading, anchor: anchor)
                proxy.scrollTo(film.id, anchor: .center)
                spoken = film.id
                source.restored()
            }
        }
    }

    private func filmCell(_ film: DetailMatches.Film, entry: ConnectionEntry, sideBySide: Bool) -> some View {
        let details = { @MainActor in source.open(film, using: entry) }
        let layout = sideBySide ? AnyLayout(HStackLayout(spacing: 16))
            : AnyLayout(VStackLayout(alignment: .leading, spacing: 7))
        let label = [film.title, film.subtitle, film.credit ?? ""].filter { !$0.isEmpty }.joined(separator: ", ")
        let still = film.route.kind == .episode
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
            .frame(width: sideBySide ? (still ? 155 : (short ? 100 : 112)) : nil)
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
