import Foundation

/// A Home identity and its placement, when known. The Home projection
/// itself carries no library.
public struct BrowseMediaRef: Hashable, Sendable {
    public let kind: BrowseMediaKind
    public let media: BrowseID
    public let series: BrowseID?
    public let library: BrowseID?

    public init(kind: BrowseMediaKind, media: BrowseID, series: BrowseID? = nil, library: BrowseID?) {
        self.kind = kind
        self.media = media
        self.series = series
        self.library = library
    }

    /// Episodes and seasons also need a parent for a cold detail read.
    public var route: BrowseDetailRoute? {
        guard let library, (kind != .episode && kind != .season) || series != nil else { return nil }
        return BrowseDetailRoute(kind: kind, media: media, series: series, library: library)
    }
}

/// A Home row's kind (server `HomeRowKind`).
public enum HomeRowKind: String, Hashable, Sendable {
    case continueWatching, collection, channels
}

/// A Home row's state (server `HomeRowState`).
public enum HomeRowState: String, Hashable, Sendable {
    case ready, empty, hidden, unavailable
}

public enum HomeWatchState: String, Hashable, Sendable {
    case unwatched, inProgress, completed
}

/// The server's watch facts for a Home item; Browse never recomputes them.
public struct HomeWatch: Hashable, Sendable {
    public let state: HomeWatchState
    /// Share watched, 0...1.
    public let progress: Double?
    public let positionSeconds: Double?
    public let durationSeconds: Double?

    public init(state: HomeWatchState, progress: Double? = nil, positionSeconds: Double? = nil,
                durationSeconds: Double? = nil) {
        self.state = state
        self.progress = progress
        self.positionSeconds = positionSeconds
        self.durationSeconds = durationSeconds
    }
}

/// The server's play hint for a Home item.
public enum HomePlaybackHint: String, Hashable, Sendable {
    case play, resume, nextEpisode

    var label: String {
        switch self {
        case .play: "Play"
        case .resume: "Resume"
        case .nextEpisode: "Play next episode"
        }
    }
}

/// What Play on a Home card starts: the server's target and hint.
public struct HomePlayback: Hashable, Sendable {
    public let target: BrowseMediaRef
    public let hint: HomePlaybackHint

    public init(target: BrowseMediaRef, hint: HomePlaybackHint) {
        self.target = target
        self.hint = hint
    }
}

/// One item of a server Home row (display projection only).
public struct HomeFeedItem: Hashable, Sendable {
    /// The occurrence's key within its row.
    public let id: String
    public let media: BrowseMediaRef
    public let title: String
    public let subtitle: String?
    public let poster: BrowseImageKey?
    public let backdrop: BrowseImageKey?
    public let watch: HomeWatch?
    public let playback: HomePlayback?

    public init(id: String, media: BrowseMediaRef, title: String, subtitle: String? = nil,
                poster: BrowseImageKey? = nil, backdrop: BrowseImageKey? = nil,
                watch: HomeWatch? = nil, playback: HomePlayback? = nil) {
        self.id = id
        self.media = media
        self.title = title
        self.subtitle = subtitle
        self.poster = poster
        self.backdrop = backdrop
        self.watch = watch
        self.playback = playback
    }
}

/// A Home channel opens the guide for a new read. This projection contains
/// no media route, player request or playback lease.
struct HomeGuideCard: Hashable, Sendable {
    let id: String
    let title: String
    let personal: Bool
    let poster: BrowseImageKey?
    let backdrop: BrowseImageKey?
    let resumeIndex: Int?
    var slot: HomeGuideSlot?

    var key: String { "channel:\(id)" }
}

enum HomeRailItem: Hashable, Identifiable {
    case media(HomeCard)
    case channel(HomeGuideCard)
    var id: String {
        switch self {
        case .media(let card): card.key
        case .channel(let card): card.key
        }
    }
}

/// One server Home row. Membership comes only from the server.
public struct HomeFeedRow: Hashable, Sendable {
    public let key: String
    public let kind: HomeRowKind
    public let title: String
    public let position: Int
    public let pinned: Bool
    public let hidden: Bool
    public let state: HomeRowState
    public let items: [HomeFeedItem]
    var channels = [HomeGuideCard]()
    public let reason: String?
    public let unavailableReason: String?
    /// The collection See all opens, for rows that have one.
    public let collection: BrowseID?

    public init(key: String, kind: HomeRowKind, title: String, position: Int, pinned: Bool = false,
                hidden: Bool = false, state: HomeRowState, items: [HomeFeedItem] = [], reason: String? = nil,
                unavailableReason: String? = nil, collection: BrowseID? = nil) {
        self.key = key
        self.kind = kind
        self.title = title
        self.position = position
        self.pinned = pinned
        self.hidden = hidden
        self.state = state
        self.items = items
        self.reason = reason
        self.unavailableReason = unavailableReason
        self.collection = collection
    }
}

/// The server's Home for the bound account.
public struct HomeSnapshot: Hashable, Sendable {
    public let rows: [HomeFeedRow]
    /// Ambiguous cache identities must stay distinct from ordinary misses.
    var unavailableTargets = Set<HomeTarget>()
    /// A notice from the source (a Home change needing recovery, storage
    /// blocked); shown above the rows.
    public let notice: String?

    public init(rows: [HomeFeedRow], notice: String? = nil) {
        self.rows = rows
        self.notice = notice
    }
}

/// How a Home read ended.
public enum HomeFeedOutcome: Hashable, Sendable {
    case ready(HomeSnapshot)
    /// The server offers no supported Home service.
    case unsupported
    /// The server no longer confirms access to the retained snapshot.
    case refused(String)
    /// A transient failure can leave the current rows on screen.
    case failure(String)
}

/// Home's status (Android `HomeStatus`).
public enum HomeStatus: Hashable, Sendable {
    case unbound, loading, ready, unsupported, error
}

/// One card of a projected Home row.
public struct HomeCard: Hashable, Sendable, Identifiable {
    let item: HomeFeedItem
    let target: HomeTarget
    let availability: HomeAvailability

    public var key: String { item.id }
    public var title: String { item.title }
    public let subtitle: String
    public var poster: BrowseImageKey? { item.poster }
    public var backdrop: BrowseImageKey? { item.backdrop }
    /// The detail route; nil while details are unavailable.
    public var open: BrowseDetailRoute? { availability.route }
    /// What Play starts, with the server's hint.
    public let play: HomePlayback?
    public let playLabel: String?
    public let resumeLabel: String?
    /// Share watched, 0...1, when the server reports a usable one.
    public let progress: Double?
    public let progressLabel: String
    public var watch: HomeWatchState? { item.watch?.state }

    public var id: String { key }
}

/// A projected Home row.
public struct HomeRowPresentation: Hashable, Sendable, Identifiable {
    public let key: String
    public let title: String
    /// The row's explanation (reason, preview size, empty or unavailable copy).
    public let subtitle: String
    public let kind: HomeRowKind
    public let state: HomeRowState
    public fileprivate(set) var cards: [HomeCard]
    var channels = [HomeGuideCard]()

    var rail: [HomeRailItem] {
        if kind == .channels { return channels.map(HomeRailItem.channel) }
        var items = cards.map(HomeRailItem.media)
        guard kind == .continueWatching else { return items }
        // The server supplies absolute mixed ordinals. Insert from left to
        // right so two adjacent channel slots do not displace each other.
        for channel in channels.sorted(by: { ($0.resumeIndex ?? .max) < ($1.resumeIndex ?? .max) }) {
            guard let index = channel.resumeIndex, index >= 0, index <= items.count else { continue }
            items.insert(.channel(channel), at: index)
        }
        return items
    }
    public let collection: BrowseID?

    public var id: String { key }

    /// The row's retained horizontal viewport.
    var viewportKey: String { kind == .continueWatching ? "home:continue-watching" : "home-row:\(key)" }
}

/// Home as the screen shows it (Android `HomeFeatureState.project`): the
/// server's rows, filtered, ordered and explained, never locally invented.
public struct HomePresentation: Hashable, Sendable {
    public let status: HomeStatus
    public let title: String
    public let message: String
    public private(set) var rows: [HomeRowPresentation]

    static let unbound = HomePresentation.project(status: .unbound, snapshot: nil, error: nil)

    static func project(status raw: HomeStatus, snapshot: HomeSnapshot?, error: String?,
                        placements: HomePlacements = HomePlacements()) -> HomePresentation {
        // Refreshing a retained Home never inserts a loading band that shifts its rows.
        let status: HomeStatus = raw == .loading && snapshot != nil ? .ready : raw
        let visible = (snapshot?.rows ?? []).filter { row in
            !(row.hidden || row.state == .hidden || (row.kind == .channels && row.channels.isEmpty))
        }
        let rows = visible.sorted { left, right in
            if left.pinned != right.pinned { return left.pinned }
            if left.position != right.position { return left.position < right.position }
            return left.key < right.key
        }.map { HomePresentation.projectRow($0, placements) }
        let title: String = switch status {
        case .unbound, .loading: "Loading Home"
        case .unsupported: "Home service unavailable"
        case .error: "Home could not be loaded"
        case .ready: rows.isEmpty ? "No visible Home rows" : "Home"
        }
        let message: String
        if let notice = snapshot?.notice {
            message = notice
        } else if status == .error, let error {
            message = error
        } else if status == .unsupported {
            message = "This server does not provide a supported Home service."
        } else if status == .ready && rows.isEmpty {
            message = "Your saved Home preferences have no visible rows."
        } else if status == .unbound || status == .loading {
            message = "Loading your server Home rows."
        } else if status == .ready {
            message = ""
        } else {
            message = "Retry Home or check the server connection."
        }
        return HomePresentation(status: status, title: title, message: message, rows: rows)
    }

    private static func projectRow(_ row: HomeFeedRow, _ placements: HomePlacements) -> HomeRowPresentation {
        let cards = row.state == .ready ? row.items.map { projectItem($0, in: row.kind, placements) } : []
        let subtitle: String = switch row.state {
        case .unavailable: row.unavailableReason ?? "This Home row is unavailable"
        case .empty: row.kind == .continueWatching && !row.channels.isEmpty ? "" : "No items in this row"
        case .ready, .hidden:
            [row.reason, row.kind == .collection ? "Preview · \(cards.count) items" : nil]
                .compactMap { $0 }.joined(separator: " · ")
        }
        var result = HomeRowPresentation(key: row.key, title: row.title, subtitle: subtitle, kind: row.kind,
                                         state: row.state, cards: cards, collection: row.collection)
        if row.state == .ready || (row.state == .empty && row.kind == .continueWatching) {
            result.channels = row.channels
        }
        return result
    }

    /// Keep the row order and occurrence keys that both scroll views use.
    mutating func update(_ changed: Set<HomeTarget>, using placements: HomePlacements) {
        for r in rows.indices {
            for c in rows[r].cards.indices {
                let card = rows[r].cards[c]
                guard changed.contains(card.target) ||
                        card.item.playback.map({ changed.contains(HomeTarget($0.target)) }) == true else { continue }
                rows[r].cards[c] = Self.projectItem(card.item, in: rows[r].kind, placements)
            }
        }
    }

    private static func projectItem(_ item: HomeFeedItem, in kind: HomeRowKind, _ placements: HomePlacements) -> HomeCard {
        // Continue Watching opens the server's action target; other rows open the item itself.
        let target = kind == .continueWatching ? (item.playback?.target ?? item.media) : item.media
        let availability = placements[target]
        let play = item.playback.flatMap { action -> HomePlayback? in
            guard let route = placements[action.target].route else { return nil }
            let ref = BrowseMediaRef(kind: route.kind, media: route.media, series: route.series, library: route.library)
            return HomePlayback(target: ref, hint: action.hint)
        }
        let subtitle = [availability.message, item.subtitle].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        let progress = item.watch?.progress.flatMap { $0.isFinite && (0...1).contains($0) ? $0 : nil }
        let resumeLabel: String? = {
            guard item.playback?.hint == .resume, let seconds = item.watch?.positionSeconds,
                  seconds.isFinite, seconds >= 0, seconds < Double(Int64.max) else { return nil }
            return "Resume · " + HomePresentation.clock(Int64(seconds))
        }()
        return HomeCard(item: item, target: HomeTarget(target), availability: availability, subtitle: subtitle, play: play,
                        playLabel: item.playback?.hint.label, resumeLabel: resumeLabel, progress: progress,
                        progressLabel: progress.map { "\(Int($0 * 100))% watched" } ?? "")
    }

    /// "1:02:03", or "4:05" under an hour.
    static func clock(_ seconds: Int64) -> String {
        let hours = seconds / 3600, minutes = seconds / 60 % 60, rest = seconds % 60
        func two(_ value: Int64) -> String { value < 10 ? "0\(value)" : "\(value)" }
        return hours > 0 ? "\(hours):\(two(minutes)):\(two(rest))" : "\(minutes):\(two(rest))"
    }
}

/// Where a Play request came from.
public enum BrowsePlaySource: String, Hashable, Sendable {
    case homeContinueWatching, homeShelf, libraryGrid
}

/// A Play request from a Browse card for the player owner (report slice 10).
public struct BrowsePlayRequest: Hashable, Sendable {
    public let route: BrowseDetailRoute
    public let hint: HomePlaybackHint
    public let source: BrowsePlaySource
}
