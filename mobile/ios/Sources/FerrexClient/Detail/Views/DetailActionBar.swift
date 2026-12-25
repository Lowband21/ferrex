import SwiftUI
import FerrexPresentationCore
import FerrexPresentationFfi

/// A page's or a season's watch controls: what Play does first, then Save and
/// the watch toggle as icons, then the overflow menu. Labels, availability and
/// places are Rust's (`DetailActionLayout`); a tap carries the revision it was
/// rendered at.
struct DetailActionBar: View {
    let shown: DetailShownActions
    /// The page's own bar; a season's is quieter.
    var prominent = true
    let activate: (DetailAction, DetailShownActions) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 4) {
                if let primary = shown.layout.primary {
                    DetailPrimaryButton(action: primary, tint: prominent ? DetailPalette.play : DetailPalette.accent) {
                        activate(primary, shown)
                    }
                }
                Spacer(minLength: 8)
                if let save = shown.layout.save {
                    DetailIconButton(action: save, symbol: "bookmark") { activate(save, shown) }
                }
                if let watch = shown.layout.watchToggle {
                    DetailIconButton(action: watch,
                                     symbol: watch.kind == .markUnwatched ? "checkmark.circle.fill" : "checkmark.circle") {
                        activate(watch, shown)
                    }
                }
                if !shown.layout.overflow.isEmpty {
                    DetailOverflowMenu(actions: shown.layout.overflow) { activate($0, shown) }
                }
            }
            if let reason = shown.layout.primary?.disabledReason {
                Text(reason)
                    .font(.footnote)
                    .foregroundStyle(DetailPalette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// The primary start: an icon and Rust's label, no box.
struct DetailPrimaryButton: View {
    let action: DetailAction
    var tint = DetailPalette.play
    let tap: () -> Void

    var body: some View {
        Button(action: tap) {
            HStack(spacing: 8) {
                Image(systemName: action.kind == .resume ? "play.circle.fill" : "play.fill")
                    .imageScale(.large)
                Text(action.label.en)
                    .font(.headline)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
            }
            .foregroundStyle(action.isEnabled ? tint : DetailPalette.muted)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!action.isEnabled)
        .accessibilityLabel(action.label.en)
        .accessibilityHint(action.disabledReason ?? "")
    }
}

/// A secondary action as an icon with Rust's label for VoiceOver.
struct DetailIconButton: View {
    let action: DetailAction
    let symbol: String
    let tap: () -> Void

    var body: some View {
        Button(action: tap) {
            Image(systemName: symbol)
                .font(.title3)
                .foregroundStyle(action.isEnabled ? DetailPalette.accent : DetailPalette.muted)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!action.isEnabled)
        .accessibilityLabel(action.label.en)
        .accessibilityHint(action.disabledReason ?? "")
    }
}

/// Start over, Clear progress, Undo and the like, in the bar's order.
struct DetailOverflowMenu: View {
    let actions: [DetailAction]
    let tap: (DetailAction) -> Void

    var body: some View {
        Menu {
            ForEach(actions, id: \.kind) { action in
                Button(role: action.role == .destructive ? .destructive : nil) {
                    tap(action)
                } label: {
                    if let reason = action.disabledReason {
                        Text(action.label.en)
                        Text(reason)
                    } else {
                        Text(action.label.en)
                    }
                }
                .disabled(!action.isEnabled)
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.title3)
                .foregroundStyle(DetailPalette.accent)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(watchBarMoreLabel().en)
    }
}

/// A recoverable state with an optional Retry, as plain text and a text button.
struct DetailNoticeRow: View {
    let title: String
    let message: String?
    let actionLabel: String?
    let enabled: Bool
    let reason: String?
    let tap: (() -> Void)?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: "exclamationmark.circle")
                .foregroundStyle(DetailPalette.warning)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                if let message, !message.isEmpty {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(DetailPalette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            if let actionLabel, let tap {
                Button(actionLabel, action: tap)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(enabled ? DetailPalette.accent : DetailPalette.muted)
                    .buttonStyle(.plain)
                    .frame(minHeight: 44)
                    .disabled(!enabled)
                    .accessibilityHint(reason ?? "")
            }
        }
        .accessibilityElement(children: .contain)
    }
}
