import SwiftUI

/// What a list row shows at its trailing edge.
public enum FerrexRowAccessory: Sendable {
    case none
    /// Navigates further.
    case disclosure
    /// The row is the chosen option.
    case checkmark
}

/// A list row (Android's drawer and settings rows): optional icon, title and
/// subtitle, an optional trailing value and accessory, at least 48 pt tall,
/// with no container. Selection is an accent tint and a 2 pt leading rule.
/// One VoiceOver element; a button when it has an action.
public struct FerrexListRow: View {
    private let title: String
    private let subtitle: String?
    private let icon: FerrexIcon?
    private let value: String?
    private let accessory: FerrexRowAccessory
    private let isSelected: Bool
    private let tone: FerrexControlTone
    private let action: (@MainActor () -> Void)?
    @Environment(\.isEnabled) private var isEnabled

    public init(_ title: String, subtitle: String? = nil, icon: FerrexIcon? = nil, value: String? = nil,
                accessory: FerrexRowAccessory = .none, isSelected: Bool = false, tone: FerrexControlTone = .standard,
                action: (@MainActor () -> Void)? = nil) {
        self.title = title
        self.subtitle = subtitle
        self.icon = icon
        self.value = value
        self.accessory = accessory
        self.isSelected = isSelected
        self.tone = tone
        self.action = action
    }

    public var body: some View {
        if let action {
            Button(action: action) { row }
                .buttonStyle(FerrexPressableButtonStyle())
                .accessibilityAddTraits(isSelected ? .isSelected : [])
        } else {
            row
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
        }
    }

    private var foreground: FerrexColorRole {
        tone.foreground(isSelected: isSelected, isEnabled: isEnabled)
    }

    private var row: some View {
        HStack(spacing: FerrexSpace.lg) {
            if let icon {
                Image(ferrexIcon: icon)
                    .imageScale(.medium)
                    .foregroundStyle(.ferrex(foreground))
                    .frame(minWidth: FerrexMetrics.iconSize)
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: FerrexSpace.xxs) {
                Text(title)
                    .ferrexFont(.bodyMedium)
                    .foregroundStyle(.ferrex(foreground))
                if let subtitle {
                    Text(subtitle)
                        .ferrexFont(.bodySmall)
                        .foregroundStyle(.ferrex(isEnabled ? .muted : .disabledMuted))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let value {
                Text(value)
                    .ferrexFont(.bodyMedium)
                    .foregroundStyle(.ferrex(isEnabled ? .muted : .disabledMuted))
                    .multilineTextAlignment(.trailing)
            }
            switch accessory {
            case .none:
                EmptyView()
            case .disclosure:
                Image(ferrexIcon: .forward)
                    .imageScale(.small)
                    .foregroundStyle(.ferrex(.muted))
                    .accessibilityHidden(true)
            case .checkmark:
                Image(ferrexIcon: .check)
                    .imageScale(.medium)
                    .foregroundStyle(.ferrex(.accent))
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, FerrexSpace.lg)
        .padding(.vertical, FerrexSpace.sm)
        .frame(minHeight: FerrexMetrics.minimumTouchTarget)
        .overlay(alignment: .leading) {
            if isSelected {
                Rectangle()
                    .fill(.ferrex(.accent))
                    .frame(width: FerrexMetrics.selectionRule)
                    .padding(.vertical, 14)
            }
        }
        .contentShape(Rectangle())
    }
}

/// A filter or choice pill: muted text at rest; selected, an accent label
/// with a check on a faint accent wash. No outline at rest, so a row of pills
/// reads as text, not as buttons in boxes. The touch target is 48 pt tall.
public struct FerrexFilterPill: View {
    private let label: String
    private let isSelected: Bool
    private let count: Int?
    private let action: @MainActor () -> Void
    @Environment(\.isEnabled) private var isEnabled

    public init(_ label: String, isSelected: Bool, count: Int? = nil, action: @escaping @MainActor () -> Void) {
        self.label = label
        self.isSelected = isSelected
        self.count = count
        self.action = action
    }

    public var body: some View {
        Button(action: action) {
            HStack(spacing: FerrexSpace.xs) {
                if isSelected {
                    Image(ferrexIcon: .check)
                        .imageScale(.small)
                        .accessibilityHidden(true)
                }
                Text(label)
                    .ferrexFont(.labelLarge)
                if let count {
                    Text("\(count)")
                        .ferrexFont(.labelMedium)
                        .foregroundStyle(.ferrex(isSelected ? .accent : .textMuted))
                }
            }
            .foregroundStyle(.ferrex(FerrexFilterPill.foreground(isSelected: isSelected, isEnabled: isEnabled)))
            .padding(.horizontal, FerrexSpace.md)
            .padding(.vertical, FerrexSpace.xs)
            .background {
                if isSelected {
                    Capsule().fill(.ferrex(.selectionWash))
                }
            }
            .frame(minHeight: FerrexMetrics.minimumTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(FerrexPressableButtonStyle())
        .accessibilityLabel(count.map { "\(label), \($0)" } ?? label)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    nonisolated static func foreground(isSelected: Bool, isEnabled: Bool) -> FerrexColorRole {
        guard isEnabled else { return .disabledMuted }
        return isSelected ? .accent : .muted
    }
}

/// A horizontally scrolling row of pills with screen-edge padding.
public struct FerrexPillBar<Content: View>: View {
    private let content: Content

    public init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    public var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: FerrexSpace.xs) {
                content
            }
            .padding(.horizontal, FerrexSpace.md)
        }
    }
}
