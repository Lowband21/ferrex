import SwiftUI

/// The press feedback every unboxed control shares: content dims while held,
/// with no container, border or scale.
public struct FerrexPressableButtonStyle: ButtonStyle {
    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        FerrexPressableBody(configuration: configuration)
    }
}

private struct FerrexPressableBody: View {
    let configuration: ButtonStyleConfiguration
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        configuration.label
            .opacity(configuration.isPressed ? 0.55 : 1)
            .animation(FerrexMotion.animation(.focus, reduceMotion: reduceMotion), value: configuration.isPressed)
    }
}

/// The system's filled button with words that can be read: dark on the light fill, and
/// light once it is off and gray.
public struct FerrexFilledButtonStyle: PrimitiveButtonStyle {
    public func makeBody(configuration: Configuration) -> some View {
        FerrexFilledButton(configuration: configuration)
    }
}

private struct FerrexFilledButton: View {
    let configuration: PrimitiveButtonStyleConfiguration
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Button(configuration)
            .buttonStyle(.borderedProminent)
            .foregroundStyle(.ferrex(isEnabled ? .canvas : .text))
    }
}

extension PrimitiveButtonStyle where Self == FerrexFilledButtonStyle {
    public static var ferrexFilled: FerrexFilledButtonStyle { FerrexFilledButtonStyle() }
}

/// How an icon button shows that it is selected: a tinted glyph, plus an
/// accent wash (header cells) or an accent rule under the cell (tabs).
public enum FerrexSelectionStyle: Sendable {
    case tint, wash, rule
}

/// An icon button's color family.
public enum FerrexControlTone: Sendable {
    /// Primary text; accent when selected.
    case standard
    /// Always accent.
    case accent
    /// Copper, for explicit playback actions.
    case play
    /// Error red, for destructive actions.
    case destructive

    func foreground(isSelected: Bool, isEnabled: Bool) -> FerrexColorRole {
        guard isEnabled else { return .disabledMuted }
        switch self {
        case .standard: return isSelected ? .accent : .text
        case .accent: return .accent
        case .play: return .playAction
        case .destructive: return .error
        }
    }
}

/// An icon-only button: the glyph in a full-size touch cell, no box. The
/// label is required because the icon replaces the text; VoiceOver reads it
/// with the button and selected traits.
public struct FerrexIconButton: View {
    private let icon: FerrexIcon
    private let label: String
    private let isSelected: Bool
    private let tone: FerrexControlTone
    private let selectionStyle: FerrexSelectionStyle
    private let action: @MainActor () -> Void
    @ScaledMetric(relativeTo: .body) private var glyphSize = FerrexMetrics.iconSize
    @Environment(\.isEnabled) private var isEnabled

    public init(_ icon: FerrexIcon, label: String, isSelected: Bool = false, tone: FerrexControlTone = .standard,
                selectionStyle: FerrexSelectionStyle = .tint, action: @escaping @MainActor () -> Void) {
        self.icon = icon
        self.label = label
        self.isSelected = isSelected
        self.tone = tone
        self.selectionStyle = selectionStyle
        self.action = action
    }

    public var body: some View {
        Button(action: action) {
            Image(ferrexIcon: icon)
                .font(.system(size: glyphSize, weight: isSelected ? .semibold : .regular))
                .foregroundStyle(.ferrex(tone.foreground(isSelected: isSelected, isEnabled: isEnabled)))
                .frame(minWidth: FerrexMetrics.minimumTouchTarget, minHeight: FerrexMetrics.minimumTouchTarget)
                .background {
                    if isSelected && selectionStyle == .wash {
                        Rectangle().fill(.ferrex(.selectionWash))
                    }
                }
                .overlay(alignment: .bottom) {
                    if isSelected && selectionStyle == .rule {
                        Rectangle().fill(.ferrex(.accent)).frame(height: FerrexMetrics.selectionRule)
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(FerrexPressableButtonStyle())
        .accessibilityLabel(label)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// What an action does, which sets its color (Android `FerrexActionRole`).
public enum FerrexActionRole: Sendable {
    case primary, secondary, retry, destructiveReset, cache, staleOffline, error, play

    /// The status tone it belongs to; `play` shares the primary tone.
    public var tone: FerrexStatusTone {
        switch self {
        case .primary, .play: .primary
        case .secondary: .secondary
        case .retry: .retry
        case .destructiveReset: .destructiveReset
        case .cache: .cache
        case .staleOffline: .staleOffline
        case .error: .error
        }
    }

    /// The label and icon color.
    public var foreground: FerrexColorRole {
        switch self {
        case .primary, .retry: .accent
        case .play: .playAction
        case .destructiveReset, .error: .error
        case .secondary, .cache, .staleOffline: .text
        }
    }
}

/// A text action with an optional leading icon, tinted by its role. It is
/// never boxed: the color, the icon and the 48 pt touch row mark it as a
/// control (Android draws filled and outlined Material buttons here).
public struct FerrexActionButton: View {
    private let label: String
    private let icon: FerrexIcon?
    private let role: FerrexActionRole
    private let action: @MainActor () -> Void
    @Environment(\.isEnabled) private var isEnabled

    public init(_ label: String, icon: FerrexIcon? = nil, role: FerrexActionRole = .primary,
                action: @escaping @MainActor () -> Void) {
        self.label = label
        self.icon = icon
        self.role = role
        self.action = action
    }

    public var body: some View {
        Button(action: action) {
            HStack(spacing: FerrexSpace.sm) {
                if let icon {
                    Image(ferrexIcon: icon)
                        .imageScale(.medium)
                        .accessibilityHidden(true)
                }
                Text(label)
                    .ferrexFont(.labelLarge)
            }
            .foregroundStyle(.ferrex(isEnabled ? role.foreground : .disabledContent))
            .frame(minHeight: FerrexMetrics.minimumTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(FerrexPressableButtonStyle())
    }
}

/// An action carried by a status view or toast.
public struct FerrexStatusAction {
    public let label: String
    public let icon: FerrexIcon?
    public let role: FerrexActionRole
    public let perform: @MainActor () -> Void

    public init(_ label: String, icon: FerrexIcon? = nil, role: FerrexActionRole = .primary,
                perform: @escaping @MainActor () -> Void) {
        self.label = label
        self.icon = icon
        self.role = role
        self.perform = perform
    }
}
