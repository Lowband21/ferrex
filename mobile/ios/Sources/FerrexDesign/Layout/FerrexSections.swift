import SwiftUI

/// A header's trailing action: an icon with its spoken label (the header
/// title is appended, as Android's "See all Movies").
public struct FerrexHeaderAction {
    public let label: String
    public let icon: FerrexIcon
    public let perform: @MainActor () -> Void

    public init(_ label: String, icon: FerrexIcon = .forward, perform: @escaping @MainActor () -> Void) {
        self.label = label
        self.icon = icon
        self.perform = perform
    }
}

/// A section or rail header: the title (a VoiceOver heading), optional
/// subtitle and an optional trailing icon action, in a 48 pt row.
public struct FerrexSectionHeader: View {
    /// `rail` is Android's rail header (17 pt semibold, primary text);
    /// `section` is `FerrexSectionTitle` (title large, accent).
    public enum Style: Sendable {
        case rail, section
    }

    private let title: String
    private let subtitle: String?
    private let style: Style
    private let action: FerrexHeaderAction?

    public init(_ title: String, subtitle: String? = nil, style: Style = .rail, action: FerrexHeaderAction? = nil) {
        self.title = title
        self.subtitle = subtitle
        self.style = style
        self.action = action
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: FerrexSpace.sm) {
                Text(title)
                    .ferrexFont(style == .rail ? FerrexTextRole.railTitle : FerrexTextRole.titleLarge)
                    .foregroundStyle(Color.ferrex(style == .rail ? FerrexColorRole.text : FerrexColorRole.accent))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                if let action {
                    FerrexIconButton(action.icon, label: "\(action.label) \(title)", tone: .accent, action: action.perform)
                }
            }
            .frame(minHeight: FerrexMetrics.minimumTouchTarget)
            if let subtitle {
                Text(subtitle)
                    .ferrexFont(.bodySmall)
                    .foregroundStyle(.ferrex(.muted))
            }
        }
    }
}

/// A titled horizontal rail of cards (Android `FerrexMobileMediaRail`): the
/// header, then a horizontally scrolling lazy row keyed by stable item ids,
/// with repeated ids kept distinct.
public struct FerrexShelf<Item, Card: View>: View {
    private let title: String
    private let subtitle: String?
    private let railKey: String
    private let entries: [FerrexShelfEntry<Item>]
    private let action: FerrexHeaderAction?
    private let card: (Item, FerrexRailOccurrence) -> Card

    /// - Parameters:
    ///   - railKey: identifies the rail, for stable occurrence keys.
    ///   - id: an item's stable id.
    ///   - card: the card for one item; use `occurrence.semanticLabel` for repeats.
    public init(_ title: String, subtitle: String? = nil, railKey: String, items: [Item], id: (Item) -> String,
                action: FerrexHeaderAction? = nil, @ViewBuilder card: @escaping (Item, FerrexRailOccurrence) -> Card) {
        self.title = title
        self.subtitle = subtitle
        self.railKey = railKey
        let occurrences = FerrexRailOccurrence.assign(railKey: railKey, itemIDs: items.map(id))
        self.entries = zip(occurrences, items).map { FerrexShelfEntry(occurrence: $0, item: $1) }
        self.action = action
        self.card = card
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: FerrexSpace.xxs) {
            FerrexSectionHeader(title, subtitle: subtitle, action: action)
                .padding(.horizontal, FerrexSpace.md)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: FerrexSpace.cardGap) {
                    ForEach(entries, id: \.occurrence.renderKey) { entry in
                        card(entry.item, entry.occurrence)
                    }
                }
                .padding(.horizontal, FerrexSpace.md)
                .padding(.vertical, 3)
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("\(title) rail")
        }
    }
}

struct FerrexShelfEntry<Item> {
    let occurrence: FerrexRailOccurrence
    let item: Item
}

/// A full-width hairline rule (Android's divider-only chrome).
public struct FerrexDivider: View {
    private let role: FerrexColorRole

    public init(_ role: FerrexColorRole = .mediaLine) {
        self.role = role
    }

    public var body: some View {
        Rectangle()
            .fill(.ferrex(role))
            .frame(height: FerrexMetrics.hairline)
            .accessibilityHidden(true)
    }
}
