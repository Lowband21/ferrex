import SwiftUI
import FerrexDesign
import PhotosUI
import FerrexConnectFfi

private struct ChannelImageOption: Identifiable {
    let key: BrowseImageKey
    let name: String
    var id: String { key.iid }
}

private enum ChannelPicture: Hashable {
    case original
    case programme(BrowseImageKey)
    case photo(UUID)
    case automatic
}

struct ChannelImageEditor: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let selection: ChannelSelection
    let cover: ChannelCoverHandle
    let slot: ChannelCoverSlot
    let cancel: () -> Void
    let saved: (ChannelCoverHandle) -> Void
    let invalidated: () -> Void

    @Environment(BrowseStore.self) private var browse: BrowseStore?
    @State private var options: [ChannelImageOption] = []
    @State private var source: ChannelPicture = .original
    @State private var library = false
    @State private var picked: PhotosPickerItem?
    @State private var photo: Data?
    @State private var processing = false
    @State private var image: UIImage?
    @State private var loaded: ChannelPicture?
    @State private var framing = ChannelFraming()
    @State private var initial = ChannelFraming()
    @State private var dragging: ChannelFraming?
    @State private var saving = false
    @State private var discard = false
    @State private var problem: String?

    private var dirty: Bool { source != .original || framing != initial }
    private var busy: Bool { saving || processing }
    private var key: BrowseImageKey? {
        switch source {
        case .original: cover.display([slot])?.key
        case .programme(let key): key
        case .photo, .automatic: nil
        }
    }

    private var change: ChannelCoverChoice? {
        guard dirty, !busy else { return nil }
        if source == .automatic { return .automatic }
        guard loaded == source, let image else { return nil }
        let crop = framing.crop(image.size, ratio: slot.ratio)
        if let key { return .library(key, crop) }
        if case .photo = source, let photo { return .photo(photo, crop) }
        return nil
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                preview
                sourceButtons
                if let images = browse?.images, !options.isEmpty {
                    suggestions(images)
                }
                Text("Saving a photo sends a resized copy to your server. Other images on this channel stay as they are.")
                    .font(.footnote).foregroundStyle(GuideInk.quiet)
            }
            .frame(maxWidth: 620, alignment: .leading)
            .padding(20)
            .frame(maxWidth: .infinity)
            .disabled(busy)
        }
        .ferrexPageTitle(slot.title)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { if dirty { discard = true } else { cancel() } }.disabled(saving)
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Save", action: save).disabled(change == nil)
            }
        }
        .interactiveDismissDisabled(dirty || saving)
        .confirmationDialog("Discard changes to this image?", isPresented: $discard, titleVisibility: .visible) {
            Button("Discard changes", role: .destructive, action: cancel)
            Button("Keep editing", role: .cancel) {}
        }
        .sheet(isPresented: $library) {
            NavigationStack {
                ChannelPicker(purpose: .artwork(slot, { key in
                    guard library, !busy, features.session == directory.session else { return }
                    source = .programme(key)
                    library = false
                }), features: features, session: directory.session)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Cancel") { library = false } }
                }
            }
            .tint(GuideInk.accent)
        }
        .overlay {
            if busy { ProgressView(saving ? "Saving…" : "Preparing photo…").padding().background(.regularMaterial) }
        }
        .ferrexFeedback(problem.map { FerrexFeedback("Channel artwork", $0, onDismiss: { problem = nil }) })
        .task { await candidates() }
        .task(id: source) { await load() }
        .task(id: picked) { await readPhoto() }
    }

    @ViewBuilder private var preview: some View {
        if source == .automatic {
            Label("Use automatic artwork", systemImage: "sparkles").font(.headline)
            Text("Ferrex will choose from the channel’s titles when you save.").foregroundStyle(GuideInk.quiet)
        } else if let image, loaded == source {
            let crop = framing.crop(image.size, ratio: slot.ratio)
            Canvas { context, size in
                let bounds = HomeChannelArt.placement(image.size, crop: crop, in: size)
                context.draw(Image(uiImage: image), in: bounds)
            }
            .aspectRatio(slot.ratio, contentMode: .fit)
            .frame(maxWidth: slot == .poster ? 200 : 530)
            .clipShape(RoundedRectangle(cornerRadius: 12))
            .overlay {
                GeometryReader { proxy in
                    Color.clear.contentShape(Rectangle()).gesture(pan(in: proxy.size, crop: crop))
                }
            }
            .frame(maxWidth: .infinity)
            .accessibilityLabel("Image preview")
            Text("Drag the picture to position it, or use the sliders.").font(.callout).foregroundStyle(GuideInk.quiet)
            control("Zoom", value: $framing.zoom, range: 1...5)
            if crop.width < 10000 { control("Horizontal position", value: $framing.horizontal) }
            if crop.height < 10000 { control("Vertical position", value: $framing.vertical) }
        } else if loaded != source {
            ProgressView("Loading image…")
        } else {
            ChannelMark(title: selection.detail.card.title, ratio: slot.ratio)
                .frame(maxWidth: 180).frame(maxWidth: .infinity)
        }
    }

    private func pan(in size: CGSize, crop: ChannelCrop) -> some Gesture {
        DragGesture(minimumDistance: 4)
            .onChanged { value in
                let original = dragging ?? framing
                dragging = original
                framing = original.moved(value.translation, from: size, crop: crop)
            }
            .onEnded { _ in dragging = nil }
    }

    private func control(_ name: String, value: Binding<Double>, range: ClosedRange<Double> = 0...1) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(name).font(.subheadline).accessibilityHidden(true)
            Slider(value: value, in: range) { Text(name) }.frame(minHeight: 44)
                .tint(GuideInk.progress)
                .accessibilityValue(value.wrappedValue.formatted(.percent.precision(.fractionLength(0))))
        }
    }

    private var sourceButtons: some View {
        VStack(alignment: .leading, spacing: 10) {
            if browse?.images != nil {
                Button("Choose from library", systemImage: "magnifyingglass") { library = true }
            }
            PhotosPicker(selection: $picked, matching: .images) {
                Label("Choose photo", systemImage: "photo")
            }
            if cover.customized(slot: slot), source != .automatic {
                Button("Use automatic artwork", systemImage: "sparkles") { source = .automatic }
            }
            if dirty {
                Button("Undo changes", systemImage: "arrow.uturn.backward") {
                    source = .original
                    framing = initial
                    problem = nil
                }
            }
        }.controlSize(.large).buttonStyle(.bordered)
    }

    private func suggestions(_ images: any BrowseImageSource) -> some View {
        VStack(alignment: .leading) {
            Text("From this channel").font(.headline).accessibilityAddTraits(.isHeader)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 12) {
                    ForEach(options) { option in
                        let selected = option.key == key
                        let width: CGFloat = slot == .poster ? 96 : 160
                        Button { source = .programme(option.key) } label: {
                            VStack(alignment: .leading) {
                                BrowseArtwork(key: option.key, images: images, width: width)
                                    .frame(width: width, height: width / slot.ratio).clipShape(RoundedRectangle(cornerRadius: 8))
                                    .overlay(alignment: .topTrailing) {
                                        if selected {
                                            Image(systemName: "checkmark.circle.fill").foregroundStyle(ShellPalette.canvas, GuideInk.accent).padding(6)
                                        }
                                    }
                                Text(option.name).font(.caption).lineLimit(2).multilineTextAlignment(.leading)
                            }.frame(width: width)
                        }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
                    }
                }
            }
        }
    }

    private func candidates() async {
        var seen: Set<String> = []
        var values: [ChannelImageOption] = []
        for row in selection.rows.prefix(50) {
            guard features.session == directory.session, !Task.isCancelled else { return }
            guard let route = row.route, let art = await features.channelArtwork(route) else { continue }
            let source: BrowseImageKey? = switch slot {
            case .poster: art.image ?? art.backdrop
            case .backdrop: art.backdrop ?? art.still ?? art.image
            case .thumbnail: art.still ?? art.backdrop ?? art.image
            }
            if let source, seen.insert(source.iid).inserted {
                values.append(ChannelImageOption(key: source, name: row.title ?? art.subtitle ?? slot.title))
            }
        }
        if !Task.isCancelled, features.session == directory.session { options = values }
    }

    private func load() async {
        let choice = source
        image = nil
        problem = nil
        loaded = nil
        let result: UIImage?
        if case .photo = choice, let photo {
            result = UIImage(data: photo)
        } else if let key {
            result = await browse?.images.image(for: key, pixelWidth: 1280)
            if result == nil, !Task.isCancelled { problem = "This image isn’t available. Try another one." }
        } else {
            result = nil
        }
        guard !Task.isCancelled, choice == source, features.session == directory.session else { return }
        if choice == .original, let result, let existing = cover.image(slot: slot) {
            initial = ChannelFraming(source: result.size, ratio: slot.ratio, saved: ChannelCrop(existing))
        }
        framing = choice == .original ? initial : ChannelFraming()
        loaded = choice
        image = result
        if case .photo = choice { return }
        photo = nil
    }

    private func readPhoto() async {
        guard let picked else { return }
        processing = true
        defer { processing = false; self.picked = nil }
        do {
            guard let bytes = try await picked.loadTransferable(type: Data.self) else { throw ArtworkDecodeError.unreadable }
            let jpeg = try await Task.detached(priority: .userInitiated) { try ChannelPhoto.prepare(bytes) }.value
            guard !Task.isCancelled, features.session == directory.session else { return }
            photo = jpeg
            source = .photo(UUID())
        } catch {
            if !Task.isCancelled { problem = "This photo couldn’t be prepared. Choose a smaller photo or another image." }
        }
    }

    private func save() {
        guard let change else { return }
        saving = true
        Task {
            do {
                let next = try await features.saveChannelCover(change, slot: slot, base: cover, in: directory.session)
                if features.session == directory.session { saved(next) }
            } catch {
                if features.session == directory.session { invalidated() }
            }
            saving = false
        }
    }
}
