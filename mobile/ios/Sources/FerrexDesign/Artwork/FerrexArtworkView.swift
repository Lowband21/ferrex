import SwiftUI

/// Artwork in its kind's frame, loaded from the environment's image source,
/// with flat placeholders for loading, pending, failed and missing art.
/// Decorative by default (cards describe it in their own label); pass
/// `accessibilityLabel` where the artwork stands alone.
public struct FerrexArtworkView: View {
    private let request: FerrexArtworkRequest?
    private let kind: FerrexArtworkKind
    private let fallbackLabel: String
    private let cornerRadius: CGFloat
    private let spokenLabel: String?
    @State private var model: FerrexArtworkModel
    @Environment(\.ferrexImageSource) private var source

    public init(_ request: FerrexArtworkRequest?, kind: FerrexArtworkKind? = nil,
                fallbackLabel: String = "Image unavailable", cornerRadius: CGFloat = FerrexRadius.artwork,
                accessibilityLabel: String? = nil) {
        self.request = request
        self.kind = kind ?? request?.kind ?? .poster
        self.fallbackLabel = fallbackLabel
        self.cornerRadius = cornerRadius
        spokenLabel = accessibilityLabel
        _model = State(initialValue: FerrexArtworkModel(request: request))
    }

    public var body: some View {
        FerrexArtworkPhaseView(phase: model.phase, kind: kind, fallbackLabel: fallbackLabel,
                               cornerRadius: cornerRadius, accessibilityLabel: spokenLabel)
            .task(id: FerrexArtworkTaskKey(request, source)) {
                await model.load(request, from: source)
            }
    }
}

/// Renders one artwork phase; for slices that own their own loading.
public struct FerrexArtworkPhaseView: View {
    private let phase: FerrexArtworkPhase
    private let kind: FerrexArtworkKind
    private let fallbackLabel: String
    private let cornerRadius: CGFloat
    private let spokenLabel: String?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public init(phase: FerrexArtworkPhase, kind: FerrexArtworkKind, fallbackLabel: String = "Image unavailable",
                cornerRadius: CGFloat = FerrexRadius.artwork, accessibilityLabel: String? = nil) {
        self.phase = phase
        self.kind = kind
        self.fallbackLabel = fallbackLabel
        self.cornerRadius = cornerRadius
        spokenLabel = accessibilityLabel
    }

    public var body: some View {
        Rectangle()
            .fill(.ferrex(.posterFallback))
            .aspectRatio(kind.aspectRatio, contentMode: .fit)
            .overlay { content }
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .animation(FerrexMotion.animation(.posterReveal, reduceMotion: reduceMotion), value: isLoaded)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(spokenLabel ?? "")
            .accessibilityValue(phase.statusLabels.joined(separator: ", "))
            .accessibilityAddTraits(.isImage)
            .accessibilityHidden(spokenLabel == nil)
    }

    private var isLoaded: Bool {
        if case .loaded = phase { return true }
        return false
    }

    @ViewBuilder
    private var content: some View {
        if case .loaded(let image, _) = phase {
            Image(decorative: image.cgImage, scale: image.scale)
                .resizable()
                .aspectRatio(contentMode: kind.fillsFrame ? .fill : .fit)
                .transition(.opacity)
        } else if let placeholder = phase.placeholder(fallbackLabel: fallbackLabel), placeholder.label != nil {
            VStack(spacing: FerrexSpace.xs) {
                if let icon = placeholder.icon {
                    Image(ferrexIcon: icon)
                        .imageScale(.medium)
                        .foregroundStyle(.ferrex(.muted))
                }
                if let label = placeholder.label {
                    Text(label)
                        .ferrexFont(.bodySmall)
                        .foregroundStyle(.ferrex(.muted))
                        .multilineTextAlignment(.center)
                        .lineLimit(3)
                }
            }
            .padding(FerrexSpace.sm)
        }
    }
}
