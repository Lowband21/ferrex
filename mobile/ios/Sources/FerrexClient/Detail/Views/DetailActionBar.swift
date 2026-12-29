import SwiftUI
import FerrexPresentationCore
import FerrexPresentationFfi

/// A title-specific tool with the same lifetime as the actions it accompanies.
struct DetailMenuTool: Identifiable {
    let id: String
    let title: String
    let symbol: String
    let hint: String
    let blocker: String?
    let perform: @MainActor () -> Void
}

/// The page's watch controls: what Play does first, then Save and
/// the watch toggle as icons, then the overflow menu. Labels, availability and
/// places are Rust's (`DetailActionLayout`); a tap carries the revision it was
/// rendered at.
struct DetailActionBar: View {
    let shown: DetailShownActions
    var tools: [DetailMenuTool] = []
    let activate: (DetailAction, DetailShownActions) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 4) {
                if let primary = shown.layout.primary {
                    DetailPrimaryButton(action: primary) {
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
                if !shown.layout.overflow.isEmpty || !tools.isEmpty {
                    DetailOverflowMenu(actions: shown.layout.overflow, tools: tools) { activate($0, shown) }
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
            .foregroundStyle(action.isEnabled ? DetailPalette.play : DetailPalette.muted)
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
    var season: String? = nil
    var tools: [DetailMenuTool] = []
    let tap: (DetailAction) -> Void

    var body: some View {
        Menu {
            if let season {
                Section(season) { choices }
            } else {
                if !tools.isEmpty {
                    Section {
                        ForEach(tools) { tool in
                            Button { tool.perform() } label: {
                                Label(tool.title, systemImage: tool.symbol)
                                if let reason = tool.blocker { Text(reason) }
                            }
                            .disabled(tool.blocker != nil)
                            .accessibilityHint(tool.blocker ?? tool.hint)
                            .accessibilityIdentifier(tool.id)
                        }
                    }
                }
                choices
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.title3)
                .foregroundStyle(DetailPalette.accent)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(season.map { "\($0) options" } ?? watchBarMoreLabel().en)
    }

    private var choices: some View {
        ForEach(actions, id: \.kind) { action in
            Button(role: action.role == .destructive ? .destructive : nil) {
                tap(action)
            } label: {
                Text(action.label.en)
                if let reason = action.disabledReason {
                    Text(reason)
                }
            }
            .disabled(!action.isEnabled)
        }
    }
}
