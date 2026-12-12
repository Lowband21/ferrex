import Observation
import FerrexPresentationCore

/// The Home destination's owner (Android `HomeController` as the phone Home
/// reads it): the server's rows for the bound account, refreshed without
/// shifting retained rows, with taps resolved against the rows on screen.
@MainActor
@Observable
public final class HomeFeedModel {
    public private(set) var presentation = HomePresentation.unbound

    @ObservationIgnored private var snapshot: HomeSnapshot?
    @ObservationIgnored private var status = HomeStatus.unbound
    @ObservationIgnored private var error: String?
    @ObservationIgnored private var stale = true
    @ObservationIgnored private var authority: Authority?
    @ObservationIgnored private var owner: BrowseOwner?
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var placements = HomePlacements()
    @ObservationIgnored private var visible = Set<HomeOccurrence>()
    @ObservationIgnored private var batch: Task<Void, Never>?
    @ObservationIgnored private var resolving = Set<HomeTarget>()
    private let source: (any HomeTargetSource)?
    private let coalesce: @MainActor () async -> Void
    private let feed: any HomeFeed

    public convenience init(feed: any HomeFeed) {
        self.init(feed: feed, coalesce: { try? await Task.sleep(for: .milliseconds(32)) })
    }

    init(feed: any HomeFeed, coalesce: @escaping @MainActor () async -> Void) {
        self.feed = feed
        self.source = feed as? any HomeTargetSource
        self.coalesce = coalesce
        placements.unknown = source == nil ? .unavailable : .checking
    }

    func bind(_ authority: Authority?) {
        guard authority != self.authority else { return }
        self.authority = authority
        generation &+= 1
        cancelBatch()
        stale = true
        // Not ready right now: the read in flight drops, the rows on screen stay.
        guard let authority else { return }
        let next = BrowseOwner(authority)
        if owner != next || source != nil {
            owner = next
            snapshot = nil
            placements.answers.removeAll()
            visible.removeAll()
        }
        status = .loading
        error = nil
        publish()
    }

    /// The account signed out: its Home goes.
    func forget() {
        authority = nil
        owner = nil
        generation &+= 1
        cancelBatch()
        visible.removeAll()
        placements.answers.removeAll()
        stale = true
        snapshot = nil
        status = .unbound
        error = nil
        publish()
    }

    /// Reads Home when it was never read for this binding or was invalidated.
    public func loadIfNeeded() async {
        guard authority != nil else { return }
        if stale { await refresh() } else { scheduleTargets() }
    }

    /// Reads Home again. Retained rows stay on screen while the read is in flight.
    public func refresh() async {
        guard let authority else { return }
        cancelBatch()
        generation &+= 1
        let token = generation
        stale = false
        status = .loading
        publish()
        let outcome = await feed.home()
        guard self.authority == authority, generation == token else { return }
        switch outcome {
        case .ready(let next):
            placements.answers.removeAll()
            snapshot = next
            status = .ready
            error = nil
        case .unsupported:
            placements.answers.removeAll()
            visible.removeAll()
            snapshot = nil
            status = .unsupported
            error = nil
        case .failure(let message):
            status = .error
            error = message
        }
        publish()
        scheduleTargets()
    }

    /// Watch changes and acknowledgements make Home stale (HOME-11); the next
    /// appearance reads it again.
    public func invalidate() {
        generation &+= 1
        stale = true
        cancelBatch()
    }

    /// The tapped card's detail route, resolved against the rows on screen.
    public func route(row: String, card: String) -> BrowseDetailRoute? {
        guard authority != nil else { return nil }
        return presentedCard(row: row, card: card)?.open
    }

    /// The tapped card's Play request, resolved against the rows on screen;
    /// only while Home itself is ready and the row is (Android `capturePlay`).
    public func playRequest(row: String, card: String) -> BrowsePlayRequest? {
        guard authority != nil, status == .ready, let presented = presentation.rows.first(where: { $0.key == row }),
              presented.state == .ready,
              let tapped = presented.cards.first(where: { $0.key == card }),
              let play = tapped.play, let route = play.target.route else { return nil }
        return BrowsePlayRequest(route: route, hint: play.hint,
                                 source: presented.kind == .continueWatching ? .homeContinueWatching : .homeShelf)
    }

    /// The collection a row's See all opens, from the server's row only; none
    /// for an unavailable row or while Home is not ready (Android `openRow`).
    public func collection(row: String) -> BrowseID? {
        guard authority != nil, status == .ready, let presented = presentation.rows.first(where: { $0.key == row }),
              presented.state != .unavailable else { return nil }
        return presented.collection
    }

    private func presentedCard(row: String, card: String) -> HomeCard? {
        presentation.rows.first(where: { $0.key == row })?.cards.first(where: { $0.key == card })
    }

    private func publish() {
        presentation = HomePresentation.project(status: status, snapshot: snapshot, error: error, placements: placements)
    }

    // MARK: Visible targets

    func setVisible(_ isVisible: Bool, row: String, card: String) {
        guard source != nil else { return }
        let occurrence = HomeOccurrence(row: row, card: card)
        if isVisible {
            guard visible.insert(occurrence).inserted else { return }
        } else {
            guard visible.remove(occurrence) != nil else { return }
            if visible.isEmpty || (!resolving.isEmpty && resolving.isDisjoint(with: demand())) {
                cancelBatch()
            }
        }
        scheduleTargets()
    }

    func retryDetails(row: String, card: String) {
        guard let tapped = presentedCard(row: row, card: card), tapped.availability == .retryable else { return }
        apply([tapped.target: .checking])
        scheduleTargets()
    }

    /// Ordered by the feed, deduplicated across rows and action targets.
    private func demand() -> [HomeTarget] {
        var wanted: [HomeTarget] = []
        var seen = Set<HomeTarget>()
        for row in presentation.rows {
            for card in row.cards where visible.contains(HomeOccurrence(row: row.key, card: card.key)) {
                if card.availability == .checking, seen.insert(card.target).inserted { wanted.append(card.target) }
                if let action = card.item.playback, placements[action.target] == .checking {
                    let target = HomeTarget(action.target)
                    if seen.insert(target).inserted { wanted.append(target) }
                }
            }
        }
        return wanted
    }

    private func cancelBatch() {
        batch?.cancel()
        batch = nil
        resolving.removeAll()
    }

    private func scheduleTargets() {
        guard let source, authority != nil, status == .ready, !stale, batch == nil, !visible.isEmpty else { return }
        let token = generation
        let coalesce = self.coalesce
        batch = Task { [weak self] in
            // Let the lazy rails present their cells together. Read demand
            // after the wait so fast scrolling can remove queued work.
            await coalesce()
            guard !Task.isCancelled, let self, token == self.generation else { return }
            let targets = Array(self.demand().prefix(50))
            guard !targets.isEmpty else { self.batch = nil; return }
            self.resolving = Set(targets)
            let routes: [BrowseDetailRoute?]?
            do {
                routes = try await source.resolveTargets(targets)
            } catch is CancellationError {
                guard !Task.isCancelled, token == self.generation else { return }
                self.batch = nil
                self.resolving.removeAll()
                return
            } catch {
                routes = nil
            }
            guard !Task.isCancelled, token == self.generation else { return }
            self.batch = nil
            self.resolving.removeAll()
            var results: [HomeTarget: HomeAvailability] = [:]
            for (index, target) in targets.enumerated() {
                guard let routes, routes.count == targets.count else { results[target] = .retryable; continue }
                if let route = routes[index], target.matches(route) {
                    results[target] = .placed(route)
                } else {
                    results[target] = .unavailable
                }
            }
            self.apply(results)
            if !self.demand().isEmpty { self.scheduleTargets() }
        }
    }

    private func apply(_ results: [HomeTarget: HomeAvailability]) {
        guard !results.isEmpty else { return }
        placements.answers.merge(results) { _, new in new }
        presentation.update(Set(results.keys), using: placements)
    }
}
