import SwiftUI

/// A poster opens the local title. Only a separate, labeled reason opens a
/// Connections query. The row is attached to Details, never to a portrait.
struct DetailRelatedRow: View {
    @Environment(\.dynamicTypeSize) private var type
    @AccessibilityFocusState private var spoken: BrowseDetailRoute?
    @State private var first: BrowseDetailRoute?
    @State private var position = Heading()
    @Namespace private var heading
    @ScaledMetric(relativeTo: .body) private var preferredWidth: CGFloat = 141
    @ScaledMetric(relativeTo: .subheadline) private var titleLine: CGFloat = 18
    @ScaledMetric(relativeTo: .caption) private var timingLine: CGFloat = 14
    let source: DetailCreditSource
    let credits: DetailCredits
    let items: [DetailRelatedItem]
    let images: any BrowseImageSource
    let page: ScrollViewProxy
    let viewport: CGSize

    // Reading this on tap avoids rebuilding all the cells while scrolling.
    private final class Heading {
        var anchor: CGFloat = 0.14
    }

    private var ready: Bool {
        if case .loading = credits.visible(source) { return false }
        return true
    }

    private var available: CGFloat { max(1, viewport.width - 32) }
    private var spacing: CGFloat { 12 }
    private var sideBySide: Bool {
        viewport.height < 420 && available >= 536 && !type.isAccessibilitySize && items.count > 1
    }

    private var width: CGFloat {
        if sideBySide {
            return (available + spacing) / (items.count > 2 ? 2.18 : 2) - spacing
        }
        let target = type.isAccessibilitySize ? min(available * 0.87, 212) : min(preferredWidth, 176)
        let count = max(1, min(items.count, Int((available + spacing) / (target + spacing))))
        if items.count == count { return min(186, (available + spacing) / CGFloat(count) - spacing) }
        // A little of the next cover signals that there is more to browse.
        let hint: CGFloat = count == 1 ? 0.22 : 0.28
        return min(target + 18, (available + spacing) / (CGFloat(count) + hint) - spacing)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Rectangle().fill(DetailPalette.line).frame(height: 1)
            DetailSectionTitle(text: "More like this")
                .id(heading)
                .onGeometryChange(for: CGFloat.self) {
                    $0.frame(in: .scrollView).minY / max(1, viewport.height - $0.size.height)
                } action: { position.anchor = $0 }
            if items.count == 1, let item = items.first, !type.isAccessibilitySize {
                card(item, compact: true)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: spacing) {
                        ForEach(items) { item in
                            card(item, compact: false)
                                .frame(width: width, alignment: .topLeading)
                                .id(item.id)
                        }
                    }
                    .scrollTargetLayout()
                }
                .fixedSize(horizontal: false, vertical: true)
                .scrollTargetBehavior(.viewAligned)
                .scrollPosition(id: $first, anchor: .leading)
            }
        }
        .accessibilityIdentifier("detail-related")
        .onChange(of: ready, initial: true) { _, ready in
            guard ready, let restore = source.relatedReturn else { return }
            let target = items.first { $0.id == restore.target }?.id ?? items.first?.id
            if let left = restore.first, let start = items.firstIndex(where: { $0.id == left }),
               let end = items.firstIndex(where: { $0.id == target }), end - start == restore.distance,
               restore.viewport == viewport, target == restore.target {
                first = left
            } else {
                first = target
            }
            let y = restore.viewport == viewport ? restore.anchor : 0.14
            page.scrollTo(heading, anchor: UnitPoint(x: 0.5, y: y))
            spoken = target
            source.restored()
        }
    }

    @ViewBuilder
    private func card(_ item: DetailRelatedItem, compact: Bool) -> some View {
        if let entry = credits.relatedPoster(item, for: source) {
            let film = item.film
            let saved: @MainActor () -> DetailRelatedPosition = {
                let end = items.firstIndex { $0.id == item.id } ?? 0
                let start = items.firstIndex { $0.id == first } ?? end
                return DetailRelatedPosition(target: item.id, first: first, distance: end - start,
                                             viewport: viewport, anchor: position.anchor)
            }
            let details: @MainActor () -> Void = {
                source.open(film, using: entry, related: saved())
            }
            let artWidth = compact ? min(104, available * 0.32) : (sideBySide ? min(94, width * 0.32) : width)
            let layout = compact || sideBySide ? AnyLayout(HStackLayout(spacing: 15))
                : AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            layout {
                Button(action: details) {
                    Color.clear.aspectRatio(2 / 3, contentMode: .fit)
                        .overlay { BrowseArtwork(key: film.poster, images: images, width: artWidth).id(film.poster) }
                        .clipShape(RoundedRectangle(cornerRadius: 5))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel([film.title, film.subtitle].filter { !$0.isEmpty }.joined(separator: ", "))
                .accessibilityHint("Open details")
                .accessibilityFocused($spoken, equals: film.route)
                .modifier(PosterCommands(title: film.title, item: film.route.item, entry: entry, shape: .portrait,
                                         details: details, admitted: { source.current },
                                         explore: { entry.open(film.route, cover: film.poster) }))
                .frame(width: artWidth)
                VStack(alignment: .leading, spacing: 4) {
                    Button(action: details) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(film.title)
                                .font(compact ? .headline : .subheadline.weight(.semibold))
                                .lineLimit(compact ? 3 : 2)
                            Text(film.subtitle)
                                .font(.caption).foregroundStyle(DetailPalette.muted)
                                .lineLimit(1)
                        }
                        // Keep the year beside its title and align the actions across the row.
                        .frame(maxWidth: .infinity, minHeight: compact ? 44 : max(44, titleLine * 2 + timingLine + 3),
                               alignment: .topLeading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHidden(true)
                    if let reason = item.reason {
                        Button { source.follow(reason, for: film, using: entry, position: saved()) } label: {
                            let label = compact ? reason.label : reason.label.replacingOccurrences(of: " · ", with: "\n")
                            let next = Text(Image(systemName: "chevron.forward")).font(.caption2.weight(.bold))
                            Text("\(label)\u{00a0}\(next)")
                                .lineLimit(type.isAccessibilitySize ? 4 : 3, reservesSpace: !compact)
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .topLeading)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(DetailPalette.accent)
                        .accessibilityLabel(reason.label)
                        .accessibilityHint("Explore this connection with \(film.title)")
                    } else {
                        Text("Suggested by TMDB")
                            .font(.footnote).foregroundStyle(DetailPalette.muted)
                            .lineLimit(type.isAccessibilitySize ? 4 : 3, reservesSpace: !compact)
                            .frame(minHeight: 44, alignment: .topLeading)
                    }
                }
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}
