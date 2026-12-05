import SwiftUI

/// A poster card for rails and grids (Android `FerrexMobileMediaCard`):
/// 2:3 artwork, an optional progress strip, then compact copy below, with no
/// card shell. The whole card is one button and one VoiceOver element whose
/// label carries title, copy, watch state, progress and artwork state.
public struct FerrexPosterCard: View {
    private let title: String
    private let subtitle: String?
    private let metadata: String?
    private let artwork: FerrexArtworkRequest?
    private let layout: FerrexMediaCardLayout
    private let state: FerrexMediaCardState
    private let fallbackLabel: String
    private let reservesTitleLines: Bool
    private let action: (@MainActor () -> Void)?
    private let onSelect: (@MainActor () -> Void)?
    @State private var artworkModel: FerrexArtworkModel
    @Environment(\.ferrexImageSource) private var source

    /// - Parameters:
    ///   - artwork: the poster to load, or nil for an item without one.
    ///   - reservesTitleLines: keep the layout's full title and copy lines even
    ///     when shorter, so peer cards in a row align (Android `alignTitleRows`).
    ///   - action: opens the item; nil makes the card static. A trailing closure is this.
    ///   - onSelect: the secondary action (Android's long press, "Select <title>"):
    ///     a long press, a context menu entry and a named VoiceOver action.
    public init(title: String, subtitle: String? = nil, metadata: String? = nil, artwork: FerrexArtworkRequest?,
                layout: FerrexMediaCardLayout = .rail, state: FerrexMediaCardState = FerrexMediaCardState(),
                fallbackLabel: String = "Image unavailable", reservesTitleLines: Bool = false,
                action: (@MainActor () -> Void)? = nil, onSelect: (@MainActor () -> Void)? = nil) {
        self.title = title
        self.subtitle = subtitle
        self.metadata = metadata
        self.artwork = artwork
        self.layout = layout
        self.state = state
        self.fallbackLabel = fallbackLabel
        self.reservesTitleLines = reservesTitleLines
        self.action = action
        self.onSelect = onSelect
        _artworkModel = State(initialValue: FerrexArtworkModel(request: artwork))
    }

    public var body: some View {
        let label = state.accessibilityLabel(title: title, subtitle: subtitle, metadata: metadata,
                                             artworkLabels: artworkModel.phase.statusLabels)
        Group {
            if let action {
                // A button already merges its label into one element; the label
                // replaces the merged text with the card's full description.
                Button(action: action) { content }
                    .buttonStyle(FerrexPressableButtonStyle())
                    .disabled(!state.isEnabled)
                    .accessibilityLabel(label)
            } else {
                content
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(label)
            }
        }
        .modifier(FerrexCardSelection(title: title, onSelect: onSelect))
    }

    private var copies: [String] {
        var seen = Set<String>()
        return [subtitle, metadata].compactMap { $0 }
            .filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty && seen.insert($0).inserted }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 3) {
            FerrexArtworkPhaseView(phase: artworkModel.phase, kind: artwork?.kind ?? .poster, fallbackLabel: fallbackLabel)
                .task(id: FerrexArtworkTaskKey(artwork, source)) { await artworkModel.load(artwork, from: source) }
            if let progress = state.progress {
                FerrexProgressStrip(fraction: progress)
            }
            Text(title)
                .ferrexFont(.cardTitle)
                .foregroundStyle(.ferrex(.text))
                .lineLimit(layout.titleLines, reservesSpace: reservesTitleLines)
                .padding(.top, FerrexSpace.xxs)
            let lines = copies.isEmpty && reservesTitleLines ? [" "] : copies
            ForEach(lines, id: \.self) { copy in
                Text(copy)
                    .ferrexFont(.cardCopy)
                    .foregroundStyle(.ferrex(.muted))
                    .lineLimit(layout.copyLines)
            }
        }
        .frame(minHeight: FerrexMetrics.minimumTouchTarget, alignment: .top)
        .contentShape(Rectangle())
    }
}

/// A card's secondary action (Android's `onLongClick`, "Select <title>"):
/// a context menu entry, which a long press opens, and a named VoiceOver action.
struct FerrexCardSelection: ViewModifier {
    let title: String
    let onSelect: (@MainActor () -> Void)?

    @ViewBuilder
    func body(content: Content) -> some View {
        if let onSelect {
            content
                .contextMenu {
                    Button {
                        onSelect()
                    } label: {
                        Label("Select", systemImage: "checkmark.circle")
                    }
                }
                .accessibilityAction(named: Text("Select \(title)")) { onSelect() }
        } else {
            content
        }
    }
}

/// A wide continue-watching card (Android `FerrexMobileContinueCard`):
/// backdrop or still artwork with the progress strip across its foot, a
/// two-line title, progress or subtitle copy, and an optional play button.
/// Opening and playing are separate controls and separate VoiceOver elements.
public struct FerrexBackdropCard: View {
    private let title: String
    private let subtitle: String?
    private let artwork: FerrexArtworkRequest?
    private let state: FerrexMediaCardState
    private let fallbackLabel: String
    private let playLabel: String
    private let onOpen: @MainActor () -> Void
    private let onPlay: (@MainActor () -> Void)?
    @State private var artworkModel: FerrexArtworkModel
    @Environment(\.ferrexImageSource) private var source

    /// - Parameters:
    ///   - subtitle: shown when the state carries no progress label.
    ///   - playLabel: the play button's spoken verb ("Play", "Resume").
    public init(title: String, subtitle: String? = nil, artwork: FerrexArtworkRequest?,
                state: FerrexMediaCardState = FerrexMediaCardState(), fallbackLabel: String = "Image unavailable",
                playLabel: String = "Play", onOpen: @escaping @MainActor () -> Void,
                onPlay: (@MainActor () -> Void)? = nil) {
        self.title = title
        self.subtitle = subtitle
        self.artwork = artwork
        self.state = state
        self.fallbackLabel = fallbackLabel
        self.playLabel = playLabel
        self.onOpen = onOpen
        self.onPlay = onPlay
        _artworkModel = State(initialValue: FerrexArtworkModel(request: artwork))
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Button(action: onOpen) {
                FerrexArtworkPhaseView(phase: artworkModel.phase, kind: artwork?.kind ?? .backdrop, fallbackLabel: fallbackLabel)
                    .task(id: FerrexArtworkTaskKey(artwork, source)) { await artworkModel.load(artwork, from: source) }
                    .overlay(alignment: .bottom) {
                        if let progress = state.progress {
                            FerrexProgressStrip(fraction: progress)
                        }
                    }
            }
            .buttonStyle(FerrexPressableButtonStyle())
            .disabled(!state.isEnabled)
            .accessibilityHidden(true)

            HStack(alignment: .top, spacing: 0) {
                Button(action: onOpen) {
                    VStack(alignment: .leading, spacing: FerrexSpace.xxs) {
                        Text(title)
                            .ferrexFont(.continueTitle)
                            .foregroundStyle(.ferrex(.text))
                            .lineLimit(2, reservesSpace: true)
                        if let copy {
                            Text(copy)
                                .ferrexFont(.continueCopy)
                                .foregroundStyle(.ferrex(.muted))
                                .lineLimit(2)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(FerrexPressableButtonStyle())
                .disabled(!state.isEnabled)
                .accessibilityLabel(state.accessibilityLabel(title: title, subtitle: subtitle, metadata: nil,
                                                             artworkLabels: artworkModel.phase.statusLabels))

                if let onPlay {
                    FerrexIconButton(.play, label: "\(playLabel) \(title)", action: onPlay)
                }
            }
        }
    }

    private var copy: String? {
        let progress = state.progressLabel.flatMap { $0.trimmingCharacters(in: .whitespaces).isEmpty ? nil : $0 }
        return progress ?? subtitle.flatMap { $0.trimmingCharacters(in: .whitespaces).isEmpty ? nil : $0 }
    }
}
