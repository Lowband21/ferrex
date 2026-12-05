import SwiftUI
import FerrexDesign
import FerrexPresentationCore

/// The session screens' colors and spacing, from the shipped tokens. Local to
/// this slice until the design system's palette replaces it.
enum SessionPalette {
    static let canvas = Color(ferrexARGB: FerrexTokens.colorBrowseCanvas)
    static let text = Color(ferrexARGB: FerrexTokens.colorBrowseText)
    static let muted = Color(ferrexARGB: FerrexTokens.colorBrowseMuted)
    static let line = Color(ferrexARGB: FerrexTokens.colorSlateLine)
    static let accent = Color(ferrexARGB: FerrexTokens.colorAccent)
    static let error = Color(ferrexARGB: FerrexTokens.colorStatusError)

    static let screenHorizontal = CGFloat(FerrexTokens.spaceScreenPhoneHorizontal)
    static let screenVertical = CGFloat(FerrexTokens.spaceScreenPhoneVertical)
    static let gapSmall = CGFloat(FerrexTokens.spaceSm)
    static let gap = CGFloat(FerrexTokens.spaceLg)
    static let gapLarge = CGFloat(FerrexTokens.spaceXxl)
    static let gapXLarge = CGFloat(FerrexTokens.spaceXxxl)
    /// Readable column width on wide phones in landscape.
    static let columnWidth: CGFloat = 560
}

/// A session screen: one readable, scrolling column that leaves room for the keyboard.
struct SessionPage<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                content()
            }
            .frame(maxWidth: SessionPalette.columnWidth, alignment: .leading)
            .padding(.horizontal, SessionPalette.screenHorizontal)
            .padding(.vertical, SessionPalette.screenVertical)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .scrollBounceBehavior(.basedOnSize)
    }
}

/// A screen's icon, title (a VoiceOver header) and one line on what it is for.
struct SessionHeader: View {
    let symbol: String
    let title: String
    let detail: String?

    var body: some View {
        VStack(alignment: .leading, spacing: SessionPalette.gapSmall) {
            Image(systemName: symbol)
                .font(.title2)
                .foregroundStyle(SessionPalette.accent)
                .accessibilityHidden(true)
            Text(title)
                .font(.title.weight(.semibold))
                .accessibilityAddTraits(.isHeader)
            if let detail {
                Text(detail)
                    .font(.body)
                    .foregroundStyle(SessionPalette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// The server a screen is about, by address or direct id.
struct SessionServerLine: View {
    let server: ServerKey

    var body: some View {
        let label = SessionServerLabel.text(for: server)
        Label {
            Text(label).lineLimit(1).truncationMode(.middle)
        } icon: {
            Image(systemName: "server.rack")
        }
        .font(.subheadline)
        .foregroundStyle(SessionPalette.muted)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Current server, \(label)")
    }
}

/// An input row: a leading icon and a hairline that turns accent when focused
/// and error-red when the input was refused. No box.
struct SessionField<Field: View>: View {
    let symbol: String
    let focused: Bool
    let invalid: Bool
    @ViewBuilder let field: () -> Field
    @ScaledMetric(relativeTo: .body) private var iconWidth: CGFloat = 24

    var body: some View {
        HStack(spacing: SessionPalette.gapSmall + 4) {
            Image(systemName: symbol)
                .foregroundStyle(focused ? SessionPalette.accent : SessionPalette.muted)
                .frame(width: iconWidth)
                .accessibilityHidden(true)
            field()
                .font(.body)
        }
        .padding(.vertical, SessionPalette.gapSmall + 4)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(invalid ? SessionPalette.error : (focused ? SessionPalette.accent : SessionPalette.line))
                .frame(height: focused || invalid ? 2 : 1)
        }
    }
}

/// A refusal under an input, announced to VoiceOver when it appears.
struct SessionProblemLine: View {
    let message: String

    var body: some View {
        Label {
            Text(message).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: "exclamationmark.circle")
        }
        .font(.footnote)
        .foregroundStyle(SessionPalette.error)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Error: \(message)")
    }
}

/// Why a screen shows again (sign-out, expiry, another server), in quiet text.
struct SessionNoticeLine: View {
    let message: String

    var body: some View {
        Label {
            Text(message).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: "info.circle")
        }
        .font(.subheadline)
        .foregroundStyle(SessionPalette.text)
        .accessibilityElement(children: .combine)
    }
}

/// The screen's one forward action: accent text and an icon, never a box.
struct SessionPrimaryAction: View {
    let title: String
    let symbol: String
    let busy: Bool
    let enabled: Bool
    let action: @MainActor () -> Void

    var body: some View {
        let progress: String = busy ? "In progress" : ""
        Button(action: action) {
            HStack(spacing: SessionPalette.gapSmall) {
                Text(title)
                    .font(.headline)
                if busy {
                    ProgressView()
                        .tint(SessionPalette.accent)
                } else {
                    Image(systemName: symbol)
                        .font(.headline)
                        .accessibilityHidden(true)
                }
            }
            .foregroundStyle(enabled ? SessionPalette.accent : SessionPalette.muted)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled || busy)
        .accessibilityLabel(title)
        .accessibilityValue(progress)
    }
}

/// One plain row: icon, label and an optional second line.
struct SessionRow: View {
    let symbol: String
    let title: String
    let detail: String?
    let tint: Color
    let enabled: Bool
    let action: @MainActor () -> Void
    @ScaledMetric(relativeTo: .body) private var iconWidth: CGFloat = 24

    var body: some View {
        Button(action: action) {
            HStack(spacing: SessionPalette.gap) {
                Image(systemName: symbol)
                    .font(.body.weight(.medium))
                    .foregroundStyle(enabled ? tint : SessionPalette.muted)
                    .frame(width: iconWidth)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.body)
                        .foregroundStyle(enabled ? SessionPalette.text : SessionPalette.muted)
                    if let detail {
                        Text(detail)
                            .font(.footnote)
                            .foregroundStyle(SessionPalette.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, SessionPalette.gapSmall + 4)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
    }
}

/// The lifecycle's (or the native) actions, in order, separated by hairlines.
/// Sign out and Reset connection are confirmed first.
struct SessionActionList: View {
    let actions: [SessionRecoveryAction]
    let enabled: Bool
    let run: @MainActor (SessionRecoveryAction) -> Void
    @State private var confirming: SessionRecoveryAction? = nil
    @State private var confirmationShown = false

    var body: some View {
        VStack(spacing: 0) {
            ForEach(Array(actions.enumerated()), id: \.offset) { _, action in
                Rectangle().fill(SessionPalette.line).frame(height: 1)
                SessionRow(symbol: action.symbol, title: action.label, detail: action.disabledReason,
                           tint: action.isDestructive ? SessionPalette.error : SessionPalette.accent,
                           enabled: enabled && action.disabledReason == nil) {
                    if action.isDestructive {
                        confirming = action
                        confirmationShown = true
                    } else {
                        run(action)
                    }
                }
                .accessibilityHint(action.hint)
            }
        }
        .confirmationDialog(confirming?.label ?? "", isPresented: $confirmationShown, titleVisibility: .visible,
                            presenting: confirming) { action in
            Button(action.label, role: .destructive) { run(action) }
            Button("Cancel", role: .cancel) {}
        } message: { action in
            Text(action.hint)
        }
    }
}
