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
    private let feed: any HomeFeed

    public init(feed: any HomeFeed) {
        self.feed = feed
    }

    func bind(_ authority: Authority?) {
        guard authority != self.authority else { return }
        self.authority = authority
        generation &+= 1
        stale = true
        // Not ready right now: the read in flight drops, the rows on screen stay.
        guard let authority else { return }
        let next = BrowseOwner(authority)
        if owner != next {
            owner = next
            snapshot = nil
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
        stale = true
        snapshot = nil
        status = .unbound
        error = nil
        publish()
    }

    /// Reads Home when it was never read for this binding or was invalidated.
    public func loadIfNeeded() async {
        guard authority != nil, stale else { return }
        await refresh()
    }

    /// Reads Home again. Retained rows stay on screen while the read is in flight.
    public func refresh() async {
        guard let authority else { return }
        generation &+= 1
        let token = generation
        stale = false
        status = .loading
        publish()
        let outcome = await feed.home()
        guard self.authority == authority, generation == token else { return }
        switch outcome {
        case .ready(let next):
            snapshot = next
            status = .ready
            error = nil
        case .unsupported:
            snapshot = nil
            status = .unsupported
            error = nil
        case .failure(let message):
            status = .error
            error = message
        }
        publish()
    }

    /// Watch changes and acknowledgements make Home stale (HOME-11); the next
    /// appearance reads it again.
    public func invalidate() {
        stale = true
    }

    /// The tapped card's detail route, resolved against the rows on screen.
    public func route(row: String, card: String) -> BrowseDetailRoute? {
        presentedCard(row: row, card: card)?.open
    }

    /// The tapped card's Play request, resolved against the rows on screen;
    /// only while Home itself is ready and the row is (Android `capturePlay`).
    public func playRequest(row: String, card: String) -> BrowsePlayRequest? {
        guard status == .ready, let presented = presentation.rows.first(where: { $0.key == row }),
              presented.state == .ready,
              let tapped = presented.cards.first(where: { $0.key == card }),
              let play = tapped.play, let route = play.target.route else { return nil }
        return BrowsePlayRequest(route: route, hint: play.hint,
                                 source: presented.kind == .continueWatching ? .homeContinueWatching : .homeShelf)
    }

    /// The collection a row's See all opens, from the server's row only; none
    /// for an unavailable row or while Home is not ready (Android `openRow`).
    public func collection(row: String) -> BrowseID? {
        guard status == .ready, let presented = presentation.rows.first(where: { $0.key == row }),
              presented.state != .unavailable else { return nil }
        return presented.collection
    }

    private func presentedCard(row: String, card: String) -> HomeCard? {
        presentation.rows.first(where: { $0.key == row })?.cards.first(where: { $0.key == card })
    }

    private func publish() {
        presentation = HomePresentation.project(status: status, snapshot: snapshot, error: error)
    }
}
