import FerrexPresentationCore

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

/// The current grant was rejected. Home must also withdraw the cards
/// that already have local placements, even before the session changes.
struct HomeAccessRefusal: Error {
    let message: String
}

/// Optional for feeds that already supply complete routes. The live source
/// returns one answer per target, in order. An explicit nil is terminal for
/// this snapshot. A failed read may be retried by the person using Home.
@MainActor
protocol HomeTargetSource: HomeFeed {
    func resolveTargets(_ targets: [HomeTarget]) async throws -> [BrowseDetailRoute?]
}

/// Catalog publications can improve a retained card without rereading Home.
/// Access withdrawal invalidates the entire read, including its pending work.
enum HomeChange {
    case access
    case catalog(HomeCatalogUpdate)
}

/// A library can disappear or change kind while a read is outstanding.
struct HomeLibrary: Hashable {
    let id: String
    let kind: BrowseLibraryKind

    static func owner(of route: BrowseDetailRoute) -> Self {
        Self(id: route.library.value, kind: route.kind == .movie ? .movies : .series)
    }
}

/// A publication affects one cache. A miss is conclusive only after a
/// successful full sync of the item's library, never while sync is in progress.
struct HomeCatalogUpdate {
    private struct Cache {
        let complete: Bool
        let match: @MainActor (HomeTarget) -> HomeAvailability?
    }

    private(set) var libraries: Set<HomeLibrary>
    // A library that disappeared during delivery cannot validate an older
    // cached route simply by returning to the list.
    private var continuouslyListed: Set<HomeLibrary>
    private var caches: [HomeLibrary: Cache] = [:]
    var completed: [HomeLibrary] { caches.compactMap { library, cache in cache.complete ? library : nil } }

    init(libraries: Set<HomeLibrary>, selected: String?, complete: Bool,
         match: @escaping @MainActor (HomeTarget) -> HomeAvailability?) {
        self.libraries = libraries
        continuouslyListed = libraries
        if let selected, let owner = libraries.first(where: { $0.id == selected }) {
            caches[owner] = Cache(complete: complete, match: match)
        }
    }

    /// While Home is in flight keep only the latest verified publication
    /// from each library that changed. No additional cache reads are needed.
    mutating func include(_ newer: Self) {
        if newer.libraries != libraries {
            libraries = newer.libraries
            continuouslyListed.formIntersection(libraries)
            caches = caches.filter { libraries.contains($0.key) }
        }
        caches.merge(newer.caches) { _, new in new }
    }

    @MainActor
    func check(_ target: HomeTarget, previous: BrowseDetailRoute?) -> HomeAvailability? {
        if let previous, !continuouslyListed.contains(.owner(of: previous)) { return .unavailable }
        var found: BrowseDetailRoute?
        for (library, cache) in caches {
            guard let match = cache.match(target) else {
                if cache.complete, previous?.library.value == library.id { return .unavailable }
                continue
            }
            guard found == nil, let route = match.route, .owner(of: route) == library,
                  previous == nil || previous == route else { return .unavailable }
            found = route
        }
        return found.map(HomeAvailability.placed)
    }
}

/// Only keep identities while a lookup is outstanding. A newer sync that
/// could place an item has already updated the corresponding card. An old
/// reply cannot resurrect an absent item or override a different placement.
struct HomeTargetBatch {
    let targets: Set<HomeTarget>
    private var listed: Set<HomeLibrary>?
    private var completed = Set<HomeLibrary>()

    init(_ targets: [HomeTarget] = []) { self.targets = Set(targets) }

    mutating func record(_ update: HomeCatalogUpdate) {
        guard !targets.isEmpty else { return }
        // Removal followed by re-listing also supersedes the old request.
        listed = listed?.intersection(update.libraries) ?? update.libraries
        completed.formUnion(update.completed)
    }

    func accepts(_ route: BrowseDetailRoute, previous: BrowseDetailRoute?) -> Bool {
        let library = HomeLibrary.owner(of: route)
        guard listed?.contains(library) != false else { return false }
        if let previous { return previous == route }
        return !completed.contains(library)
    }
}

@MainActor
protocol HomeUpdateSource: HomeFeed {
    var homeAuthority: Authority? { get }
    func observeHome(_ receive: @escaping @MainActor (HomeChange) -> Void)
}
