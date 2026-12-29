import SwiftUI
import FerrexDesign
import FerrexConnectFfi

struct ChannelArtEditor: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let selection: ChannelSelection
    let art: ChannelGuideArt
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var type
    @Environment(BrowseStore.self) private var browse: BrowseStore?
    @State private var editor: ChannelCoverSlot?
    @State private var problem: String?
    @State private var loading = true
    @State private var readID = UUID()
    @State private var current: ChannelCoverHandle?

    private var card: ChannelCard { selection.detail.card }

    var body: some View {
        NavigationStack {
            Group {
                if let editor, let current {
                    ChannelImageEditor(features: features, directory: directory, selection: selection,
                                       cover: current, slot: editor, cancel: { self.editor = nil },
                                       saved: updated, invalidated: reload)
                        .id(editor)
                } else {
                    choices
                        .navigationTitle("Channel artwork")
                        .toolbar {
                            ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
                        }
                }
            }
            .navigationBarTitleDisplayMode(.inline)
            .background(ShellPalette.canvas)
        }
        .tint(GuideInk.accent)
        .ferrexFeedback(problem.map { FerrexFeedback("Channel artwork", $0, onDismiss: { problem = nil }) })
        .task(id: readID) {
            guard editor == nil else { return }
            loading = true
            let image = await art.load(card, reloading: true)
            guard !Task.isCancelled, directory.visit == art.visit else { return }
            current = image
            loading = false
        }
        .onChange(of: art.visit) { _, next in if next != directory.visit { dismiss() } }
    }

    private var choices: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text(card.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
                if loading {
                    ProgressView("Loading artwork…")
                } else if let current {
                    Text("Choose an image to change. Use artwork from this channel, search your library or select a photo.")
                        .foregroundStyle(GuideInk.quiet)
                    option(.backdrop, detail: "Wide cards in the guide and on Home", cover: current)
                    option(.poster, detail: "Channel posters in your library", cover: current)
                    option(.thumbnail, detail: "Small previews", cover: current)
                } else {
                    Text("Artwork couldn’t be loaded. Check your connection and try again.")
                    Button("Try again") { readID = UUID() }.controlSize(.large).buttonStyle(.bordered)
                }
            }
            .frame(maxWidth: 620, alignment: .leading)
            .padding(20)
            .frame(maxWidth: .infinity)
        }
    }

    private func option(_ slot: ChannelCoverSlot, detail: String, cover: ChannelCoverHandle) -> some View {
        Button { problem = nil; editor = slot } label: {
            let layout = type.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
                : AnyLayout(HStackLayout(spacing: 16))
            layout {
                let width: CGFloat = slot == .poster ? 64 : 96
                if let source = cover.display([slot]), let images = browse?.images {
                    HomeChannelArt(key: source.key, crop: source.image, images: images, title: card.title,
                                   width: width, ratio: slot.ratio).id(source.key).frame(width: width)
                } else {
                    ChannelMark(title: card.title, ratio: slot.ratio).frame(width: width)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(slot.title).font(.headline)
                    Text(detail).font(.callout).foregroundStyle(GuideInk.quiet)
                    Text(cover.customized(slot: slot) ? "Custom" : "Automatic").font(.caption).foregroundStyle(GuideInk.accent)
                }.frame(maxWidth: .infinity, alignment: .leading)
                if !type.isAccessibilitySize { Image(systemName: "chevron.right").accessibilityHidden(true) }
            }
            .multilineTextAlignment(.leading)
            .padding(14)
            .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 12))
        }.buttonStyle(.plain)
    }

    private func updated(_ cover: ChannelCoverHandle) {
        guard directory.visit == art.visit, features.session == directory.session else { return }
        art.install(cover, for: card.id)
        current = cover
        editor = nil
    }

    private func reload() {
        editor = nil
        problem = "The change couldn’t be confirmed. Check the latest artwork before editing again."
        current = nil
        readID = UUID()
    }
}
