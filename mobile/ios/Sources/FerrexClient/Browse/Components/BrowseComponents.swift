import SwiftUI
import UIKit
import FerrexDesign

/// Browse's colors, by FerrexDesign role (`FerrexColorRole`).
enum BrowsePalette {
    static var canvas: Color { FerrexColorRole.canvas.color }
    static var drawer: Color { FerrexColorRole.drawer.color }
    static var text: Color { FerrexColorRole.text.color }
    static var muted: Color { FerrexColorRole.muted.color }
    static var line: Color { FerrexColorRole.slateLine.color }
    static var accent: Color { FerrexColorRole.accent.color }
    static var progress: Color { FerrexColorRole.progress.color }
    static var error: Color { FerrexColorRole.error.color }
    static var warning: Color { FerrexColorRole.warning.color }
    static var posterFallback: Color { FerrexColorRole.posterFallback.color }
    static var play: Color { FerrexColorRole.playAction.color }
}

/// Keep disabled labels readable over both the guide and sheet material.
/// The system still owns focus, activation and disabled semantics.
struct BrowsePrimaryAction: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .foregroundStyle(enabled ? BrowsePalette.canvas : BrowsePalette.muted)
            .multilineTextAlignment(.center)
            .padding(.horizontal, 18).padding(.vertical, 8)
            .frame(minHeight: 48)
            .background(enabled ? BrowsePalette.accent : BrowsePalette.drawer, in: Capsule())
            .contentShape(Capsule())
            .opacity(configuration.isPressed && enabled ? 0.78 : 1)
    }
}

/// A one-pixel rule.
struct BrowseRule: View {
    var body: some View {
        Rectangle().fill(BrowsePalette.line).frame(height: 1).accessibilityHidden(true)
    }
}

/// An action offered when a section has no content.
struct BrowseRecoveryAction {
    let label: String
    var symbol: String?
    let perform: @MainActor () -> Void
}

/// Replaces a missing page, rail or search result. Feedback over existing
/// content belongs to the screen's feedback host.
struct BrowseEmptyState: View {
    enum Tone {
        case neutral, stale, error
    }

    let title: String
    var message = ""
    var tone = Tone.neutral
    var loading = false
    var action: BrowseRecoveryAction?

    var body: some View {
        VStack(spacing: 8) {
            if loading {
                ProgressView().tint(BrowsePalette.accent)
            } else if let symbol {
                Image(systemName: symbol).font(.title2).foregroundStyle(color).accessibilityHidden(true)
            }
            Text(title).font(.headline).foregroundStyle(BrowsePalette.text)
            if !message.isEmpty {
                Text(message).font(.callout).foregroundStyle(BrowsePalette.muted)
            }
            if let action {
                Button(action: action.perform) {
                    if let symbol = action.symbol { Label(action.label, systemImage: symbol) }
                    else { Text(action.label) }
                }
                .frame(minHeight: 44)
                .foregroundStyle(BrowsePalette.accent)
            }
        }
        .multilineTextAlignment(.center)
        .padding(.vertical, 16)
        .frame(maxWidth: .infinity)
        .accessibilityElement(children: .contain)
    }

    private var symbol: String? {
        switch tone {
        case .neutral: nil
        case .stale: "clock.arrow.circlepath"
        case .error: "exclamationmark.triangle"
        }
    }

    private var color: Color {
        switch tone {
        case .neutral: BrowsePalette.muted
        case .stale: BrowsePalette.warning
        case .error: BrowsePalette.error
        }
    }
}

/// A full-cell icon control for headers: selection is an accent underline,
/// never a box; VoiceOver reads its name, state and badge.
struct BrowseIconButton: View {
    let symbol: String
    let label: String
    var selected = false
    var badge = 0
    var enabled = true
    var value: String?
    let action: @MainActor () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.body.weight(selected ? .semibold : .regular))
                .foregroundStyle(enabled ? (selected ? BrowsePalette.accent : BrowsePalette.text)
                                         : BrowsePalette.muted.opacity(0.4))
                .frame(minWidth: 44, minHeight: 44)
                .overlay(alignment: .bottom) {
                    Rectangle().fill(BrowsePalette.accent).frame(height: 2).opacity(selected ? 1 : 0)
                }
                .overlay(alignment: .topTrailing) {
                    if badge > 0 {
                        Text("\(badge)")
                            .font(.caption2.weight(.bold))
                            .foregroundStyle(BrowsePalette.canvas)
                            .padding(.horizontal, 4)
                            .background(Capsule().fill(BrowsePalette.accent))
                            .offset(x: -2, y: 4)
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .accessibilityLabel(label)
        .accessibilityValue(value ?? (badge > 0 ? "\(badge) applied filter groups" : ""))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// Artwork from the injected image source, with a flat fallback while it is
/// missing or loading. Decorative: the card carries the accessible name.
struct BrowseArtwork: View {
    let key: BrowseImageKey?
    let images: any BrowseImageSource
    var symbol: String? = "film"
    /// The card's width in points, when the card sets it: the source is asked
    /// for that many pixels (a backdrop's sized tier is chosen from them).
    var width: CGFloat? = nil
    @State private var image: UIImage?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.displayScale) private var displayScale

    private struct Request: Hashable {
        let key: BrowseImageKey?
        let pixelWidth: CGFloat?
    }

    var body: some View {
        let request = Request(key: key, pixelWidth: width.map { ($0 * max(displayScale, 1)).rounded(.up) })
        ZStack {
            BrowsePalette.posterFallback
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
                    .transition(.opacity)
            } else if let symbol {
                Image(systemName: symbol)
                    .font(.title3)
                    .foregroundStyle(BrowsePalette.muted.opacity(0.6))
            }
        }
        .clipped()
        .accessibilityHidden(true)
        .task(id: request) {
            image = nil
            guard let key = request.key else { return }
            let loaded: UIImage?
            if let pixelWidth = request.pixelWidth {
                loaded = await images.image(for: key, pixelWidth: pixelWidth)
            } else {
                loaded = await images.image(for: key)
            }
            guard !Task.isCancelled else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) { image = loaded }
        }
    }
}

/// A poster card: artwork, title and one line of detail.
struct BrowsePosterCard: View {
    let card: BrowseCard
    let images: any BrowseImageSource
    let open: (@MainActor () -> Void)?
    var sweep: Date? = nil
    var square = false
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        let caption = card.libraryMetadata?.caption(wide: false, genres: [])
        Button { open?() } label: {
            VStack(alignment: .leading, spacing: 6) {
                BrowseArtwork(key: card.poster, images: images, symbol: square ? "music.note" : "film")
                    .aspectRatio(square ? 1 : 2.0 / 3.0, contentMode: .fit)
                    .modifier(LibrarySweep(start: sweep))
                    .overlay(alignment: .bottomLeading) {
                        if let badge = card.watch?.badge {
                            Text(badge)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(BrowsePalette.text)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 3)
                                .background(BrowsePalette.canvas.opacity(0.85))
                        }
                    }
                Text(card.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(BrowsePalette.text)
                    .lineLimit(2...(type.isAccessibilitySize ? 4 : 2))
                    .multilineTextAlignment(.leading)
                if card.libraryMetadata != nil {
                    LibraryFactLine(value: caption?.primary ?? card.subtitle.replacingOccurrences(of: " • ", with: " · "))
                } else {
                    Text(card.subtitle)
                        .font(.caption)
                        .foregroundStyle(BrowsePalette.muted)
                        .lineLimit(1)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(open == nil)
        .opacity(open == nil ? 0.55 : 1)
        .browseCardAccessibility(card, opens: open != nil, metadata: caption?.primary)
    }
}

/// A wide card: a poster beside the facts already in the cache, with Play
/// when a player owner is injected (Android's wide card `onPlay`), otherwise
/// a line saying playback is chosen on the details page.
struct BrowseWideCard: View {
    let card: BrowseCard
    let images: any BrowseImageSource
    let open: (@MainActor () -> Void)?
    var play: (@MainActor () -> Void)? = nil
    var canExplore: (@MainActor () -> Bool)? = nil
    var sweep: Date? = nil
    @ScaledMetric(relativeTo: .headline) private var artWidth: CGFloat = 84

    var body: some View {
        HStack(alignment: .top, spacing: 4) {
            if let canExplore, open != nil {
                openButton.modifier(TurnablePoster(title: card.title, target: card.route,
                                                   route: .browse(.libraries), details: open, shape: .full,
                                                   cover: card.poster, backdrop: card.backdrop, admitted: canExplore))
            } else {
                openButton
            }
            if let play {
                Button(action: play) {
                    Image(systemName: "play.circle")
                        .font(.title2)
                        .foregroundStyle(BrowsePalette.play)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Play \(card.title)")
            }
        }
    }

    private var openButton: some View {
        let caption = card.libraryMetadata?.caption(wide: true, genres: card.facts?.genres ?? [])
        return Button { open?() } label: {
            HStack(alignment: .top, spacing: 12) {
                BrowseArtwork(key: card.poster, images: images)
                    .aspectRatio(2.0 / 3.0, contentMode: .fit)
                    .modifier(LibrarySweep(start: sweep))
                    .frame(width: min(artWidth, 168))
                let reading = caption == nil ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
                    : AnyLayout(LibraryReadingLayout(artHeight: min(artWidth, 168) * 1.5))
                reading {
                    Text(card.title)
                        .font(.headline)
                        .foregroundStyle(BrowsePalette.text)
                        .lineLimit(2)
                        .modifier(LibrarySweep(start: sweep, underline: true))
                    let original = Text(card.facts?.line ?? card.subtitle)
                        .font(.caption)
                        .foregroundStyle(BrowsePalette.muted)
                        .lineLimit(2)
                    if let caption {
                        original.hidden().accessibilityHidden(true)
                        LibraryWideFacts(caption: caption)
                    } else {
                        original
                    }
                    if let synopsis = card.facts?.synopsis {
                        Text(synopsis)
                            .font(.footnote)
                            .foregroundStyle(BrowsePalette.muted)
                            .lineLimit(3)
                    }
                    if let badge = card.watch?.badge {
                        Text(badge)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(BrowsePalette.accent)
                    }
                    if play == nil, open != nil {
                        Text("Open Details to choose playback")
                            .font(.caption)
                            .foregroundStyle(BrowsePalette.muted)
                    }
                }
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.vertical, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(open == nil)
        .opacity(open == nil ? 0.55 : 1)
        .browseCardAccessibility(card, opens: open != nil, metadata: caption?.full)
    }
}

extension View {
    /// One VoiceOver element per card: its title, its detail line and badge,
    /// and whether it opens.
    func browseCardAccessibility(_ card: BrowseCard, opens: Bool, metadata: String? = nil) -> some View {
        let value = [metadata ?? card.subtitle, card.watch?.badge].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
        return accessibilityElement(children: .ignore)
            .accessibilityLabel(card.title)
            .accessibilityValue(value)
            .accessibilityHint(opens ? "Opens details" : "Details are unavailable until the library cache is ready")
            .accessibilityAddTraits(.isButton)
    }
}
