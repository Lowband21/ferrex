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
    var initials: String? = nil
    var didLoad: ((DetailImageRef, UIImage?) -> Void)? = nil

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
                } else if let initials, !initials.isEmpty {
                    LinearGradient(colors: [.white.opacity(0.13), DetailPalette.accent.opacity(0.04),
                                            DetailPalette.canvas.opacity(0.48)],
                                   startPoint: .topLeading, endPoint: .bottomTrailing)
                    Text(initials)
                        .font(.headline.weight(.semibold))
                        .lineLimit(1).minimumScaleFactor(0.6)
                        .foregroundStyle(DetailPalette.text.opacity(0.92))
                } else {
                    Image(systemName: placeholder)
                        .font(.title3)
                        .foregroundStyle(DetailPalette.muted.opacity(0.6))
                }
            }
            // Rotation or a text-size change asks again at the new size.
            .task(id: DetailArtworkKey(ref: ref, width: size.width.rounded(), height: size.height.rounded())) {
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
        didLoad?(ref, loaded)
    }
}

/// What one artwork slot's loading is keyed on.
private struct DetailArtworkKey: Hashable {
    let ref: DetailImageRef?
    let width: CGFloat
    let height: CGFloat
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
