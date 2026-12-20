import SwiftUI
import FerrexConnectFfi

/// Session-local metadata for only the rows that appeared. The image pipeline
/// owns caching the actual pixels. Reloading the guide invalidates old reads.
@Observable @MainActor
final class ChannelGuideArt {
    private(set) var visit: UUID?
    private(set) var service: ChannelCoversHandle?
    private(set) var images: [String: ChannelCoverHandle] = [:]
    var editing = false
    @ObservationIgnored private var order: [String] = []
    @ObservationIgnored private var directory: ChannelDirectory?
    @ObservationIgnored private weak var features: LiveFeatureData?

    func bind(_ directory: ChannelDirectory?, features: LiveFeatureData) async {
        self.features = features
        self.directory = directory
        visit = directory?.visit
        service = nil
        images = [:]
        order.removeAll()
        guard let directory, !directory.cards.isEmpty else { return }
        let result = try? await features.channelCovers(directory)
        guard !Task.isCancelled, visit == directory.visit, features.session == directory.session else { return }
        service = result
    }

    func load(_ card: ChannelCard, reloading: Bool = false) async -> ChannelCoverHandle? {
        guard let directory, let features, let service, !card.unavailable else { return nil }
        if !reloading, let cached = images[card.id] { return cached }
        let before = images[card.id]
        let image = try? await features.channelCover(card, service: service, in: directory)
        guard !Task.isCancelled, visit == directory.visit, features.session == directory.session else { return nil }
        // Never let a slower read overwrite an edit (or an intervening refresh).
        if images[card.id] !== before { return images[card.id] }
        if let image { install(image, for: card.id) }
        return image
    }

    func install(_ image: ChannelCoverHandle, for id: String) {
        images[id] = image
        order.removeAll { $0 == id }
        order.append(id)
        if order.count > 96 { images[order.removeFirst()] = nil }
    }
}

extension ChannelCoverSlot {
    var title: String {
        switch self {
        case .poster: "Poster"
        case .backdrop: "Backdrop"
        case .thumbnail: "Thumbnail"
        }
    }

    var category: BrowseImageKey.Category {
        switch self {
        case .poster: .poster
        case .backdrop: .backdrop
        case .thumbnail: .episode
        }
    }

    var ratio: CGFloat { self == .poster ? 2.0 / 3 : 16.0 / 9 }
}

extension ChannelCoverHandle {
    func display(_ slots: [ChannelCoverSlot]) -> (image: HomeChannelArtwork, key: BrowseImageKey)? {
        for slot in slots {
            if let source = image(slot: slot), let key = HomeGuideSlot.image(source, uploaded: slot.category) {
                return (source, key)
            }
        }
        return nil
    }
}

struct GuideCover: View {
    let card: ChannelCard
    let visit: UUID?
    let width: CGFloat
    @Environment(ChannelGuideArt.self) private var art: ChannelGuideArt?
    @Environment(BrowseStore.self) private var browse: BrowseStore?

    private var ready: UUID? {
        guard visit == art?.visit, !card.unavailable, art?.service != nil else { return nil }
        return visit
    }

    var body: some View {
        Group {
            if ready != nil, let cover = art?.images[card.id], let browse,
               let source = cover.display([.backdrop, .thumbnail, .poster]) {
                HomeChannelArt(key: source.key, crop: source.image, images: browse.images, title: card.title, width: width, ratio: 1.5)
                    .id(source.key)
            } else {
                ChannelMark(title: card.title)
            }
        }
        .frame(width: width)
        .accessibilityHidden(true)
        .task(id: ready) { if ready != nil { _ = await art?.load(card) } }
    }
}
