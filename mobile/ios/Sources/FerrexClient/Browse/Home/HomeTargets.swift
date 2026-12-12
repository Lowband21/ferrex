/// A typed identity can occur on several shelves, as an item, a playback
/// target or both. A card's occurrence key is only unique within its row.
struct HomeTarget: Hashable, Sendable {
    let kind: BrowseMediaKind
    let media: BrowseID

    init(_ ref: BrowseMediaRef) {
        kind = ref.kind
        media = ref.media
    }

    func matches(_ route: BrowseDetailRoute) -> Bool {
        route.media == media && route.kind == kind && ((kind != .episode && kind != .season) || route.series != nil)
    }
}

struct HomeOccurrence: Hashable {
    let row: String
    let card: String
}

enum HomeAvailability: Hashable, Sendable {
    case checking
    case placed(BrowseDetailRoute)
    case unavailable
    case retryable

    var route: BrowseDetailRoute? {
        if case .placed(let route) = self { return route }
        return nil
    }

    var message: String? {
        switch self {
        case .checking: "Checking availability…"
        case .placed: nil
        case .unavailable: "Details unavailable"
        case .retryable: "Tap to retry details"
        }
    }
}

/// Placement updates overlay the original item, leaving the server's
/// membership, watch status, artwork and playback hint untouched.
struct HomePlacements {
    var answers: [HomeTarget: HomeAvailability] = [:]
    var unknown: HomeAvailability = .unavailable

    subscript(_ ref: BrowseMediaRef) -> HomeAvailability {
        answers[HomeTarget(ref)] ?? ref.route.map(HomeAvailability.placed) ?? unknown
    }
}

/// Optional for feeds that already supply complete routes. The live source
/// returns one answer per target, in order. An explicit nil is terminal for
/// this snapshot. A failed read may be retried by the person using Home.
@MainActor
protocol HomeTargetSource: HomeFeed {
    func resolveTargets(_ targets: [HomeTarget]) async throws -> [BrowseDetailRoute?]
}
