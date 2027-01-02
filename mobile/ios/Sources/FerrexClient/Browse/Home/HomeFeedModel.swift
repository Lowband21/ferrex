import Observation
import FerrexPresentationCore

/// The Home destination's owner (Android `HomeController` as the phone Home
/// reads it): the server's rows for the bound account, refreshed without
/// shifting retained rows, with taps resolved against the rows on screen.
@MainActor
@Observable
public final class HomeFeedModel {
    public private(set) var presentation = HomePresentation.unbound
    let channelCards = HomeGuideRows()
    /// A policy or library grant can change without changing Browse's authority.
    private(set) var readRevision: UInt64 = 0

    @ObservationIgnored private var snapshot: HomeSnapshot?
    @ObservationIgnored private var status = HomeStatus.unbound
    @ObservationIgnored private var error: String?
    @ObservationIgnored private var stale = true
    /// The last read got no usable answer. A refusal is one.
    @ObservationIgnored private var unread = false
    @ObservationIgnored private var authority: Authority?
    @ObservationIgnored private var owner: BrowseOwner?
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var placements = HomePlacements()
    @ObservationIgnored private var visible = Set<HomeOccurrence>()
    @ObservationIgnored private var batch: Task<Void, Never>?
    @ObservationIgnored private var resolving = HomeTargetBatch()
    @ObservationIgnored private var pendingCatalog: HomeCatalogUpdate?
    private let source: (any HomeTargetSource)?
    private let updates: (any HomeUpdateSource)?
    private let coalesce: @MainActor () async -> Void
    private let feed: any HomeFeed

    public convenience init(feed: any HomeFeed) {
        self.init(feed: feed, coalesce: { try? await Task.sleep(for: .milliseconds(32)) })
    }

    init(feed: any HomeFeed, coalesce: @escaping @MainActor () async -> Void) {
        self.feed = feed
        self.source = feed as? any HomeTargetSource
        self.updates = feed as? any HomeUpdateSource
        self.coalesce = coalesce
        placements.unknown = source == nil ? .unavailable : .checking
        updates?.observeHome { [weak self] change in self?.receive(change) }
    }

    func bind(_ authority: Authority?) {
        guard authority != self.authority else { return }
        self.authority = authority
        readRevision &+= 1
        generation &+= 1
        cancelBatch()
        stale = true
        guard let authority else {
            if source != nil || updates != nil {
                discardRows()
                status = .unbound
                error = nil
                publish()
            }
            return
        }
        let next = BrowseOwner(authority)
        if owner != next || source != nil || updates != nil {
            owner = next
            discardRows()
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
        discardRows()
        stale = true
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
        guard let authority, hasAccess else { return }
        cancelBatch()
        pendingCatalog = nil
        generation &+= 1
        let token = generation
        stale = false
        unread = false
        status = .loading
        publish()
        let outcome = await feed.home()
        guard self.authority == authority, generation == token, hasAccess else { return }
        let latest = pendingCatalog
        pendingCatalog = nil
        switch outcome {
        case .ready(let next):
            placements.answers.removeAll()
            for target in next.unavailableTargets { placements.answers[target] = .unavailable }
            channelCards.reset()
            snapshot = next
            status = .ready
            error = nil
        case .unsupported:
            discardRows()
            status = .unsupported
            error = nil
        case .refused(let message):
            refuse(message)
        case .failure(let message):
            unread = true
            status = .error
            error = message
        }
        publish(reconciling: status == .ready ? latest : nil)
        scheduleTargets()
    }

    /// The server is back in the same session: Home is read again when its
    /// last read got no answer.
    func restored() async {
        if unread { await refresh() }
    }

    /// Watch changes and acknowledgements make Home stale (HOME-11); the next
    /// appearance reads it again.
    public func invalidate() {
        generation &+= 1
        pendingCatalog = nil
        stale = true
        cancelBatch()
    }

    func canOpenChannel(_ card: HomeGuideCard, in row: String) -> Bool {
        guard hasAccess, status == .ready, !stale, !channelCards.unavailable.contains(card.id),
              let shown = presentation.rows.first(where: { $0.key == row }) else { return false }
        return shown.rail.contains(.channel(card))
    }

    /// The tapped card's detail route, resolved against the rows on screen.
    public func route(row: String, card: String) -> BrowseDetailRoute? {
        guard hasAccess else { return nil }
        return presentedCard(row: row, card: card)?.open
    }

    /// The tapped card's Play request, resolved against the rows on screen;
    /// only while Home itself is ready and the row is (Android `capturePlay`).
    public func playRequest(row: String, card: String) -> BrowsePlayRequest? {
        guard hasAccess, status == .ready,
              let presented = presentation.rows.first(where: { $0.key == row }),
              presented.state == .ready,
              let tapped = presented.cards.first(where: { $0.key == card }),
              let play = tapped.play, let route = play.target.route else { return nil }
        return BrowsePlayRequest(route: route, hint: play.hint,
                                 source: presented.kind == .continueWatching ? .homeContinueWatching : .homeShelf)
    }

    /// The collection a row's See all opens, from the server's row only; none
    /// for an unavailable row or while Home is not ready (Android `openRow`).
    public func collection(row: String) -> BrowseID? {
        guard hasAccess, status == .ready,
              let presented = presentation.rows.first(where: { $0.key == row }),
              presented.state != .unavailable else { return nil }
        return presented.collection
    }

    private var hasAccess: Bool {
        guard let authority else { return false }
        guard let updates else { return true }
        return updates.homeAuthority == authority
    }

    private func presentedCard(row: String, card: String) -> HomeCard? {
        presentation.rows.first(where: { $0.key == row })?.cards.first(where: { $0.key == card })
    }

    private func publish(reconciling update: HomeCatalogUpdate? = nil) {
        var next = HomePresentation.project(status: status, snapshot: snapshot, error: error, placements: placements)
        if let update {
            let changed = reconcile(update, in: next.rows)
            if !changed.isEmpty { next.update(changed, using: placements) }
        }
        presentation = next
    }

    private func discardRows() {
        channelCards.reset()
        snapshot = nil
        pendingCatalog = nil
        placements.answers.removeAll()
        visible.removeAll()
    }

    private func refuse(_ message: String) {
        discardRows()
        status = .error
        error = message
        // Invalidate old buttons without starting another read. A new
        // binding or an explicit Retry can load Home again.
        readRevision &+= 1
    }

    private func receive(_ change: HomeChange) {
        switch change {
        case .access:
            cancelBatch()
            generation &+= 1
            stale = true
            discardRows()
            error = nil
            status = authority == nil ? .unbound : .loading
            publish()
            readRevision &+= 1
        case .catalog(let update):
            guard hasAccess else { return }
            // A sync can publish after the feed builds its snapshot but
            // before this actor receives it. Reconcile both the retained
            // cards now and the incoming rows before exposing their actions.
            if status == .loading, !stale {
                if pendingCatalog == nil { pendingCatalog = update } else { pendingCatalog?.include(update) }
            }
            resolving.record(update)
            let changed = reconcile(update, in: presentation.rows)
            if !changed.isEmpty { presentation.update(changed, using: placements) }
        }
    }

    private func reconcile(_ update: HomeCatalogUpdate, in rows: [HomeRowPresentation]) -> Set<HomeTarget> {
        var changed = Set<HomeTarget>()
        var seen = Set<HomeTarget>()
        func check(_ ref: BrowseMediaRef) {
            let target = HomeTarget(ref)
            guard seen.insert(target).inserted, placements.answers[target] != .unavailable else { return }
            let previous = placements[ref]
            if let next = update.check(target, previous: previous.route), next != previous {
                placements.answers[target] = next
                changed.insert(target)
            }
        }
        for row in rows {
            for card in row.cards {
                check(card.item.media)
                if let action = card.item.playback { check(action.target) }
            }
        }
        return changed
    }

    // MARK: Visible targets

    func setVisible(_ isVisible: Bool, row: String, card: String) {
        guard source != nil else { return }
        let occurrence = HomeOccurrence(row: row, card: card)
        if isVisible {
            guard visible.insert(occurrence).inserted else { return }
        } else {
            guard visible.remove(occurrence) != nil else { return }
            if visible.isEmpty || (!resolving.targets.isEmpty && resolving.targets.isDisjoint(with: demand())) {
                cancelBatch()
            }
        }
        scheduleTargets()
    }

    func retryDetails(row: String, card: String, target: HomeTarget) {
        guard hasAccess, status == .ready, !stale,
              let tapped = presentedCard(row: row, card: card), tapped.target == target,
              tapped.availability == .retryable else { return }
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
        resolving = HomeTargetBatch()
    }

    private func scheduleTargets() {
        guard let source, hasAccess, status == .ready, !stale, batch == nil, !visible.isEmpty else { return }
        let token = generation
        let coalesce = self.coalesce
        batch = Task { [weak self] in
            // Let the lazy rails present their cells together. Read demand
            // after the wait so fast scrolling can remove queued work.
            await coalesce()
            guard !Task.isCancelled, let self, token == self.generation else { return }
            let targets = Array(self.demand().prefix(50))
            guard !targets.isEmpty else { self.batch = nil; return }
            self.resolving = HomeTargetBatch(targets)
            let routes: [BrowseDetailRoute?]?
            do {
                routes = try await source.resolveTargets(targets)
            } catch let refusal as HomeAccessRefusal {
                guard !Task.isCancelled, token == self.generation else { return }
                self.cancelBatch()
                self.refuse(refusal.message)
                self.publish()
                return
            } catch is CancellationError {
                guard !Task.isCancelled, token == self.generation else { return }
                self.batch = nil
                self.resolving = HomeTargetBatch()
                return
            } catch {
                routes = nil
            }
            guard !Task.isCancelled, token == self.generation else { return }
            self.batch = nil
            let checked = self.resolving
            self.resolving = HomeTargetBatch()
            guard self.hasAccess else { return }
            var results: [HomeTarget: HomeAvailability] = [:]
            for (index, target) in targets.enumerated() {
                // A late lookup cannot undo a deletion, or a transient failure
                // take away a placement independently supplied by sync.
                guard self.placements.answers[target] != .unavailable else { continue }
                let previous = self.placements.answers[target]?.route
                guard let routes, routes.count == targets.count else {
                    if previous == nil { results[target] = .retryable }
                    continue
                }
                if let route = routes[index], target.matches(route), checked.accepts(route, previous: previous) {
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
