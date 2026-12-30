import SwiftUI

/// A separate reading surface keeps the location in the underlying drawer.
struct DetailCreditGrid: View {
    let model: DetailCreditListing
    let images: any BrowseImageSource
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var type
    @AccessibilityFocusState private var spoken: BrowseDetailRoute?
    @State private var retry = 0
    @State private var compactTitle = false
    @State private var returnTo: BrowseDetailRoute?

    var body: some View {
        NavigationStack {
            ScrollViewReader { reader in
                ScrollView {
                    VStack(alignment: .leading, spacing: 18) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Credits in your library")
                                .font(.subheadline.weight(.medium)).foregroundStyle(DetailPalette.accent)
                            Text(model.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
                        }
                        .onGeometryChange(for: Bool.self) { frame in
                            frame.frame(in: .scrollView).maxY < 0
                        } action: { compactTitle = $0 }
                        LazyVGrid(columns: columns, alignment: .leading, spacing: 20) {
                            ForEach(model.films) { film in
                                cell(film).id(film.route)
                            }
                            if model.next != nil && model.restoring == nil && !model.failed {
                                ProgressView("Loading more")
                                    .padding(.vertical, 16)
                                    .task(id: model.next) { _ = await model.more() }
                            }
                        }
                        if model.failed {
                            VStack(alignment: .leading, spacing: 6) {
                                Text("Couldn’t load more credits.").foregroundStyle(DetailPalette.muted)
                                Button("Try again") { retry += 1 }
                                    .frame(minHeight: 44).foregroundStyle(DetailPalette.accent)
                            }
                        }
                    }
                    .padding(16)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                // Let the grid include a restored page before scrolling to its ID.
                .onChange(of: returnTo) { _, route in
                    guard let route else { return }
                    reader.scrollTo(route, anchor: .center)
                    spoken = route
                }
                .task(id: retry) {
                    if model.restoring != nil {
                        returnTo = await model.restore()
                    } else if model.failed {
                        await model.more()
                    }
                }
            }
            .background(DetailPalette.canvas.ignoresSafeArea())
            .foregroundStyle(DetailPalette.text)
            .navigationTitle(compactTitle ? model.title : "")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }.tint(DetailPalette.accent)
                }
            }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    private var columns: [GridItem] {
        [GridItem(.adaptive(minimum: type.isAccessibilitySize ? 218 : 125, maximum: 258),
                  spacing: 14, alignment: .topLeading)]
    }

    private func cell(_ film: DetailMatches.Film) -> some View {
        let lines = [film.title, film.subtitle, film.credit ?? ""].filter { !$0.isEmpty }
        return Button {
            model.open(film)
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                CreditPosterSlot(film: film, images: images)
                    .padding(.bottom, 3)
                Text(film.title).font(.subheadline.weight(.semibold))
                    .lineLimit(type.isAccessibilitySize ? nil : 3)
                if !film.subtitle.isEmpty {
                    Text(film.subtitle).font(.caption).foregroundStyle(DetailPalette.muted)
                }
                if let job = film.credit, !job.isEmpty {
                    Text(job).font(.caption.weight(.medium)).foregroundStyle(DetailPalette.accent)
                }
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(lines.joined(separator: ", "))
        .accessibilityHint("Open details")
        .accessibilityFocused($spoken, equals: film.route)
    }
}

/// A still keeps its widescreen frame. In a mixed row, the movie beside
/// it and the trailing See all button set the common height.
struct CreditPosterSlot: View {
    let film: DetailMatches.Film
    let images: any BrowseImageSource

    var body: some View {
        DetailPalette.raised
            .aspectRatio(2 / 3, contentMode: .fit)
            .overlay {
                if film.route.kind == .episode {
                    VStack(spacing: 10) {
                        Image(systemName: "tv").font(.caption).foregroundStyle(DetailPalette.muted)
                        Color.clear.aspectRatio(16 / 9, contentMode: .fit)
                            .overlay { BrowseArtwork(key: film.poster, images: images, symbol: "tv", width: 200) }
                            .clipped()
                    }
                } else {
                    BrowseArtwork(key: film.poster, images: images, width: 200)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 6))
    }
}
