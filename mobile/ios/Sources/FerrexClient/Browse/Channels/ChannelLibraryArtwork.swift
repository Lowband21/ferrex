import SwiftUI
import FerrexConnectFfi
import FerrexFoundation

/// A library title can supply more than its search poster. Preserve each
/// source's intrinsic category when using it in another slot.
struct ChannelLibraryArtwork: View {
    let features: LiveFeatureData
    let session: FeatureSession
    let row: MediaSearchResult
    let slot: ChannelCoverSlot
    let choose: (BrowseImageKey) -> Void
    @Environment(BrowseStore.self) private var browse: BrowseStore?
    @State private var options: [BrowseImageKey]?

    var body: some View {
        PageScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text(row.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
                if let options, let images = browse?.images, !options.isEmpty {
                    Text("Choose an image to frame as your \(slot.title.lowercased()). You can adjust it before saving.")
                        .font(.callout).foregroundStyle(GuideInk.quiet)
                    ForEach(options, id: \.self) { key in
                        LibraryImageOption(key: key, images: images) {
                            guard isCurrent else { return }
                            choose(key)
                        }
                    }
                } else if options == nil {
                    ProgressView("Checking artwork…")
                } else {
                    ContentUnavailableView("No artwork available", systemImage: "photo",
                                           description: Text("Go back and choose another title."))
                }
            }
            .padding(20)
            .frame(maxWidth: 540, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(ShellPalette.canvas)
        .navigationTitle("Choose image")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: row.route) {
            options = nil
            guard isCurrent else { options = []; return }
            let detail = await features.channelArtwork(row.route)
            guard !Task.isCancelled, isCurrent else { return }
            options = Self.images(for: row, detail: detail, slot: slot)
        }
    }

    private var isCurrent: Bool {
        session.fullAccess && features.session == session &&
            session.scope.permitted.contains(row.route.library.value) && (try? features.current(session)) != nil
    }

    static func images(for row: MediaSearchResult, detail: ChannelArtwork?, slot: ChannelCoverSlot) -> [BrowseImageKey] {
        guard row.route.media == row.media, row.kind == row.route.kind, detail == nil || detail?.route == row.route else { return [] }
        let options: [BrowseImageKey?] = switch slot {
        case .poster: [detail?.image, row.poster, detail?.backdrop, detail?.still]
        case .backdrop: [detail?.backdrop, detail?.still, detail?.image, row.poster]
        case .thumbnail: [detail?.still, detail?.backdrop, row.poster, detail?.image]
        }
        var seen = Set<String>()
        return options.compactMap { key in
            guard let key, !key.iid.isEmpty, seen.insert(key.iid).inserted else { return nil }
            return key
        }
    }
}

private struct LibraryImageOption: View {
    let key: BrowseImageKey
    let images: any BrowseImageSource
    let choose: () -> Void
    @State private var image: UIImage?
    @State private var failed = false
    private var label: String {
        switch key.category {
        case .poster: "Poster"
        case .backdrop: "Backdrop"
        case .episode: "Episode still"
        }
    }

    var body: some View {
        Button(action: choose) {
            VStack(alignment: .leading, spacing: 10) {
                if let image {
                    Image(uiImage: image).resizable().scaledToFit()
                        .frame(maxHeight: 248).clipShape(RoundedRectangle(cornerRadius: 9))
                    Label("Use \(label.lowercased())", systemImage: "crop")
                        .font(.headline).foregroundStyle(GuideInk.accent)
                } else if failed {
                    Text("\(label) unavailable").foregroundStyle(GuideInk.quiet)
                } else {
                    ProgressView("Loading \(label.lowercased())…")
                }
            }
            .padding(14).frame(maxWidth: .infinity)
            .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 14))
        }
        .buttonStyle(.plain)
        .disabled(image == nil)
        .task(id: key) {
            image = nil
            failed = false
            let loaded = await images.image(for: key, pixelWidth: 840)
            guard !Task.isCancelled else { return }
            image = loaded
            failed = loaded == nil
        }
    }
}
