import Foundation

/// A media card's layout in a rail or grid (Android `MobileMediaCardLayout`).
public enum FerrexMediaCardLayout: Sendable {
    case rail, compactRail, grid, denseGrid

    public var titleLines: Int {
        switch self {
        case .rail, .grid: 2
        case .compactRail, .denseGrid: 1
        }
    }

    public var copyLines: Int {
        switch self {
        case .rail, .grid: 2
        case .compactRail, .denseGrid: 1
        }
    }
}

/// Watch state as the server reports it; the card shows it, never infers it.
public enum FerrexWatchState: Sendable {
    case unwatched, inProgress, watched

    /// The spoken state (Android `MobileMediaWatchState.label`).
    public var label: String {
        switch self {
        case .unwatched: "Unwatched"
        case .inProgress: "In progress"
        case .watched: "Watched"
        }
    }
}

/// What a media card reports besides its copy: progress, watch state and
/// availability (Android `MobileMediaCardState`).
public struct FerrexMediaCardState: Equatable, Sendable {
    /// Playback progress, 0...1, or nil for none.
    public let progress: Double?
    /// Spoken progress, such as "42 min left".
    public let progressLabel: String?
    public let watchState: FerrexWatchState?
    public let isEnabled: Bool

    public init(progress: Double? = nil, progressLabel: String? = nil, watchState: FerrexWatchState? = nil,
                isEnabled: Bool = true) {
        // A 0/0 position over a zero duration is NaN, which clamping keeps; it means no progress.
        self.progress = progress.flatMap { $0.isFinite ? min(max($0, 0), 1) : nil }
        self.progressLabel = progressLabel
        self.watchState = watchState
        self.isEnabled = isEnabled
    }

    /// The card's badges in Android's order: watch state, progress, artwork
    /// state, then "Unavailable"; blanks dropped, duplicates removed.
    public func badges(artworkLabels: [String] = []) -> [String] {
        var badges: [String] = []
        if let watchState { badges.append(watchState.label) }
        if let progressLabel { badges.append(progressLabel) }
        badges += artworkLabels
        if !isEnabled { badges.append("Unavailable") }
        return Self.distinctNonBlank(badges)
    }

    /// The single VoiceOver label for a card: title, copy, then badges.
    public func accessibilityLabel(title: String, subtitle: String?, metadata: String?,
                                   artworkLabels: [String] = []) -> String {
        Self.distinctNonBlank([title, subtitle ?? "", metadata ?? ""] + badges(artworkLabels: artworkLabels))
            .joined(separator: ". ")
    }

    private static func distinctNonBlank(_ values: [String]) -> [String] {
        var seen = Set<String>()
        return values.filter { value in
            !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && seen.insert(value).inserted
        }
    }
}

/// One item's place in a rail: its stable id and which repeat of that id it
/// is, so a rail that lists an item twice keeps distinct, stable identities
/// (Android `MediaRailIdentityResolver`).
public struct FerrexRailOccurrence: Hashable, Sendable {
    public let railKey: String
    public let itemID: String
    /// Zero for the first appearance of `itemID` in the rail.
    public let occurrence: Int

    /// The identity to key views by: the id, then `#2`, `#3`, ... for repeats.
    public var renderKey: String {
        occurrence == 0 ? itemID : "\(itemID)#\(occurrence + 1)"
    }

    /// The spoken title, marking repeats.
    public func semanticLabel(_ title: String) -> String {
        occurrence == 0 ? title : "\(title), duplicate \(occurrence + 1)"
    }

    /// Occurrences for a rail's item ids, in order.
    public static func assign(railKey: String, itemIDs: [String]) -> [FerrexRailOccurrence] {
        var seen: [String: Int] = [:]
        return itemIDs.map { id in
            let occurrence = seen[id, default: 0]
            seen[id] = occurrence + 1
            return FerrexRailOccurrence(railKey: railKey, itemID: id, occurrence: occurrence)
        }
    }
}
