import SwiftUI
import FerrexConnectFfi

/// A channel never borrows a neighbouring movie's Play button or target.
struct HomeChannelCard: View {
    let card: HomeGuideCard
    let images: any BrowseImageSource
    let reads: HomeGuideRows
    let features: LiveFeatureData?
    let open: (@MainActor () -> Void)?
    @ScaledMetric(relativeTo: .subheadline) private var width: CGFloat = 248
    @State private var cell = UUID()

    var body: some View {
        let wide = card.resumeIndex != nil
        let size = wide ? min(width, 496) : min(width / 2, 248)
        let unavailable = reads.unavailable.contains(card.id)
        let detail = reads.details[card.id]
        let title = unavailable ? "Channel unavailable" : (detail?.title ?? card.title)
        let personal = detail?.personal ?? card.personal
        let label = detail == nil && card.slot == nil ? "Channel" : (personal ? "Personal channel" : "Lineup")
        let progress = detail?.fact.flatMap { fact in
            detail?.programme == nil || card.personal != personal ? nil : card.slot?.progress(for: fact)
        }
        Button { open?() } label: {
            VStack(alignment: .leading, spacing: 6) {
                art(wide: wide, size: size, title: title, hidden: unavailable)
                    .overlay(alignment: .bottom) {
                        if let progress, !unavailable {
                            ProgressView(value: progress).tint(GuideInk.progress)
                                .accessibilityLabel("Channel progress")
                        }
                    }
                Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(BrowsePalette.text)
                    .lineLimit(2, reservesSpace: true).multilineTextAlignment(.leading)
                if !unavailable {
                    Label(label, systemImage: "dot.radiowaves.left.and.right")
                        .font(.caption.weight(.medium)).foregroundStyle(GuideInk.accent)
                    Text(detail?.subtitle ?? "Open guide").font(.caption).foregroundStyle(BrowsePalette.muted)
                        .lineLimit(2, reservesSpace: true).multilineTextAlignment(.leading)
                }
            }
            .frame(width: size, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain).disabled(open == nil || unavailable)
        .accessibilityElement(children: .combine)
        .accessibilityHint(unavailable ? "Refresh Home to check this channel" : "Opens the channel guide")
        .onAppear { request() }
        .onChange(of: reads.visit) { _, _ in request() }
        .onChange(of: card) { _, _ in request() }
        .onDisappear { reads.hide(cell) }
    }

    private func request() {
        if let features { reads.show(cell, channel: card.id, features: features) }
    }

    @ViewBuilder private func art(wide: Bool, size: CGFloat, title: String, hidden: Bool) -> some View {
        let source = wide ? card.backdrop : card.poster
        let crop = wide ? card.slot?.backdrop : card.slot?.poster
        let ratio: CGFloat = wide ? 16.0 / 9.0 : 2.0 / 3.0
        if !hidden, let source, let crop {
            HomeChannelArt(key: source, crop: crop, images: images, title: title, width: size, ratio: ratio)
                .id(source)
        } else {
            ChannelMark(title: title, ratio: ratio)
        }
    }
}

struct HomeChannelArt: View {
    let key: BrowseImageKey
    let crop: HomeChannelArtwork
    let images: any BrowseImageSource
    let title: String
    let width: CGFloat
    let ratio: CGFloat
    @Environment(\.displayScale) private var scale
    @State private var image: UIImage?

    var body: some View {
        ChannelMark(title: title, ratio: ratio)
            .overlay {
                if let image {
                    GeometryReader { proxy in
                        let area = Self.placement(image.size, crop: crop, in: proxy.size)
                        Image(uiImage: image).resizable()
                            .frame(width: area.width, height: area.height)
                            .offset(x: area.minX, y: area.minY)
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .accessibilityHidden(true)
            .task(id: key) {
                image = nil
                let loaded = await images.image(for: key, pixelWidth: (width * max(1, scale)).rounded(.up))
                if !Task.isCancelled { image = loaded }
            }
    }

    static func placement(_ image: CGSize, crop: HomeChannelArtwork, in target: CGSize) -> CGRect {
        placement(image, crop: ChannelCrop(crop), in: target)
    }

    static func placement(_ image: CGSize, crop: ChannelCrop, in target: CGSize) -> CGRect {
        let width = image.width * CGFloat(crop.width) / 10000
        let height = image.height * CGFloat(crop.height) / 10000
        guard width > 0, height > 0 else { return .zero }
        let factor = max(target.width / width, target.height / height)
        return CGRect(x: (target.width - width * factor) / 2 - image.width * CGFloat(crop.x) * factor / 10000,
                      y: (target.height - height * factor) / 2 - image.height * CGFloat(crop.y) * factor / 10000,
                      width: image.width * factor, height: image.height * factor)
    }
}
