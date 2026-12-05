import SwiftUI
import UIKit

/// One piece of detail artwork from the image source, over a flat placeholder
/// that names nothing (missing art is not an error, DET-04).
struct DetailArtwork: View {
    let ref: DetailImageRef?
    /// The VoiceOver label; nil keeps the image out of the accessibility tree.
    let label: String?
    let placeholder: String
    let images: (any DetailImageSource)?

    @Environment(\.displayScale) private var displayScale
    @State private var image: UIImage? = nil

    var body: some View {
        GeometryReader { proxy in
            let size = proxy.size
            ZStack {
                DetailPalette.artFallback
                if let image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                        .frame(width: size.width, height: size.height)
                        .clipped()
                } else {
                    Image(systemName: placeholder)
                        .font(.title3)
                        .foregroundStyle(DetailPalette.muted.opacity(0.6))
                }
            }
            .task(id: ref) {
                await load(size: size)
            }
        }
        .clipped()
        .modifier(DetailArtworkAccessibility(label: label))
    }

    private func load(size: CGSize) async {
        guard let ref, let images else {
            image = nil
            return
        }
        let loaded = await images.image(for: ref, size: size, scale: displayScale)
        guard !Task.isCancelled else { return }
        image = loaded
    }
}

private struct DetailArtworkAccessibility: ViewModifier {
    let label: String?

    @ViewBuilder
    func body(content: Content) -> some View {
        if let label {
            content
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(label)
                .accessibilityAddTraits(.isImage)
        } else {
            content.accessibilityHidden(true)
        }
    }
}
