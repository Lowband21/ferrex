import SwiftUI

/// Lives in the space between the header and transport. A compact row
/// keeps landscape controls in place even when the card arrives late.
struct StoryPauseView: View {
    let story: StoryController
    let card: StoryPauseCard

    var body: some View {
        ViewThatFits(in: .vertical) {
            shell(compact: false).fixedSize(horizontal: false, vertical: true)
            shell(compact: true)
        }
        .privacySensitive()
        .accessibilityAction(.escape) { story.dismiss(card) }
    }

    private func shell(compact: Bool) -> some View {
        VStack(spacing: 0) {
            row(compact: compact)
            if !compact, let alternate = card.alternateLabel {
                Divider().background(.white.opacity(0.2))
                Button { story.choose(card, alternate: true) } label: {
                    Text(verbatim: alternate)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .font(.subheadline.weight(.medium))
                        .padding(.horizontal, 14)
                }
                .accessibilityIdentifier("story-pause-secondary")
            }
        }
        .foregroundStyle(.white)
        .buttonStyle(.plain)
        .frame(maxWidth: compact ? 580 : 420)
        .background(.black.opacity(0.82), in: RoundedRectangle(cornerRadius: 14))
        .overlay { RoundedRectangle(cornerRadius: 14).stroke(.white.opacity(0.24)).allowsHitTesting(false) }
    }

    private func row(compact: Bool) -> some View {
        HStack(spacing: 0) {
            Button { story.choose(card) } label: {
                if compact {
                    HStack(spacing: 12) {
                        Text(verbatim: card.canRead ? card.heading : card.message)
                            .font(.subheadline)
                            .lineLimit(1)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        shortcut.layoutPriority(1)
                    }
                    .padding(.leading, 12)
                    .frame(minHeight: 44)
                } else {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(verbatim: card.heading)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.white.opacity(0.84))
                        if !card.message.isEmpty {
                            Text(verbatim: card.message).font(.body).lineLimit(4)
                        }
                        shortcut
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 14)
                    .padding(.vertical, 10)
                }
            }
            .multilineTextAlignment(.leading)
            .accessibilityLabel(Text(verbatim: [card.heading, card.message, card.label]
                .filter { !$0.isEmpty }.joined(separator: ". ")))
            .accessibilityIdentifier("story-pause-action")
            Menu {
                if compact, let alternate = card.alternateLabel {
                    Button { story.choose(card, alternate: true) } label: { Text(verbatim: alternate) }
                }
                if card.choice != .open {
                    Button("Open Story", systemImage: "clock.arrow.circlepath") { story.choose(card, explore: true) }
                }
                Button("Dismiss for now", systemImage: "xmark") { story.dismiss(card) }
                Button("Hide on this device", systemImage: "eye.slash") { story.setHidden(true) }
            } label: {
                Image(systemName: "ellipsis.circle").frame(width: 44, height: 44)
            }
            .accessibilityLabel("Story options")
        }
    }

    private var shortcut: some View {
        HStack(spacing: 4) {
            Text(verbatim: card.label)
            Image(systemName: "chevron.right").accessibilityHidden(true)
        }
        .font(.subheadline.weight(.semibold))
        .lineLimit(1)
        .foregroundStyle(.tint)
    }
}
