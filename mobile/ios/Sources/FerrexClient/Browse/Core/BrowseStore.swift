import Observation
import struct FerrexConnectFfi.CatalogTarget
import FerrexPresentationCore
import FerrexPresentationFfi

/// Browse's owner for the Home, Libraries and Search destinations: their
/// models, the retained viewports and the sources they read. It outlives the
/// destination views (the shell rebuilds `BrowseRoot` whenever a detail page
/// opens or closes), so queries, selections and scroll positions survive
/// navigation. Integration creates one per signed-in shell, injects it with
/// `.environment(store)`, binds it to the session's authority, and asks it for
/// Browse's part of the shell envelope.
///
/// With no store in the environment, `BrowseRoot` shows the explicit
/// unavailable state: Browse never presents fixture content as real.
@MainActor
@Observable
public final class BrowseStore {
    public let library: LibraryBrowseModel
    /// Home, when a feed is injected; without one Home shows the unavailable state.
    public let home: HomeFeedModel?
    /// Search, when a service is injected; without one Search shows the unavailable state.
    public let search: MediaSearchModel?
    var features: LiveFeatureData?
    @ObservationIgnored weak var catalogPlayer: PlayerController?
    /// One audio output for this verified session, independent of the visible tab.
    private(set) var listening: CatalogBrowser?
    var showingMusic = false
    /// One-shot jump from Home or Search. Never part of a saved viewport.
    var selectedCatalogTitle: CatalogTarget?

    func listen(_ browser: CatalogBrowser) {
        if listening !== browser { listening?.close() }
        listening = browser
        showingMusic = true
    }

    func stopListening(_ expected: CatalogBrowser? = nil) {
        if let expected, listening !== expected { return }
        let old = listening
        listening = nil
        showingMusic = false
        old?.close()
    }
    /// The bound authority; nil while signed out or while the session is not ready.
    public private(set) var authority: Authority?
    /// The account and server Browse's state belongs to; kept through a
    /// not-ready trip (an outage, a reconnect), cleared by `signOut()`.
    @ObservationIgnored private var owner: BrowseOwner?
    /// The viewport recency mark at the last `envelope(updating:)`.
    @ObservationIgnored private var mergedThrough: UInt64 = 0
    /// Bumps whenever the binding changes; destination views key their reads by it.
    public private(set) var bindingRevision: UInt64 = 0
    public let viewports: BrowseViewportRetention
    let images: any BrowseImageSource
    let playback: (any BrowsePlaybackLauncher)?
    let recovery: (any BrowseRecoveryActions)?

    public init(catalog: any LibraryCatalog, home: (any HomeFeed)? = nil, search: (any SearchService)? = nil,
                images: any BrowseImageSource, playback: (any BrowsePlaybackLauncher)? = nil,
                recovery: (any BrowseRecoveryActions)? = nil) {
        let viewports = BrowseViewportRetention()
        self.viewports = viewports
        self.library = LibraryBrowseModel(catalog: catalog, viewports: viewports)
        self.home = home.map { HomeFeedModel(feed: $0) }
        self.search = search.map { MediaSearchModel(service: $0) }
        self.images = images
        self.playback = playback
        self.recovery = recovery
    }

    /// Binds every destination to `authority` (`NativeSessionIdentity.authority`
    /// while ready, nil otherwise). Nil (an outage, a reconnect, a re-login in
    /// flight) only drops answers in flight: libraries, selections, viewports,
    /// the query and Home stay, as the shell keeps its binding then. Another
    /// account or server starts over; the same one under a new epoch reads
    /// again with its selections. A sign-out forgets everything (`signOut()`).
    public func bind(_ authority: Authority?) {
        guard authority != self.authority else { return }
        stopListening()
        selectedCatalogTitle = nil
        self.authority = authority
        if let authority {
            let next = BrowseOwner(authority)
            if owner != next {
                viewports.removeAll()
                owner = next
            }
        }
        library.bind(authority)
        home?.bind(authority)
        search?.bind(authority)
        bindingRevision &+= 1
    }

    /// The account signed out (or the session ended): nothing of it stays.
    public func signOut() {
        stopListening()
        selectedCatalogTitle = nil
        authority = nil
        owner = nil
        viewports.removeAll()
        library.forget()
        home?.forget()
        search?.forget()
        bindingRevision &+= 1
    }

    /// The server is back in the same session. Each destination reads again
    /// what the outage left unread, also while another page covers it.
    func restored() {
        Task { await library.restored() }
        if let home { Task { await home.restored() } }
        if let search { Task { await search.retry() } }
    }

    /// The navigation anchor of `destination`'s root as Browse last saw it,
    /// for the shell to pass with `SelectDestination` and `Open`.
    public func anchor(for destination: NavDestination) -> ViewportAnchor? {
        switch destination {
        case .libraries:
            return library.viewportKey.flatMap { viewports.viewport(for: $0) }?.anchor
        case .home:
            return home == nil ? nil : viewports.viewport(for: HomeScreen.viewportKey)?.anchor
        case .search:
            return search.flatMap { viewports.viewport(for: $0.state.viewportKey) }?.anchor
        default:
            return nil
        }
    }

    /// `envelope` with Browse's fields replaced: the tab, each kind's library,
    /// the layout, each library's selection, Browse's own viewports and the
    /// search draft. Other
    /// fields (identity, frame routes, collection layout and visits, other
    /// slices' viewports) pass through. The shell slice stores the result
    /// (`PhoneShellModel.changeEnvelope`); integration maps it onto the draft.
    public func envelope(updating envelope: ShellEnvelope) -> ShellEnvelope {
        shellEnvelopeBounded(envelope: ShellEnvelope(
            identity: envelope.identity,
            tab: library.tab.shellTab,
            movieLibraryId: library.selectedLibraryIDs[.movies]?.value,
            seriesLibraryId: library.selectedLibraryIDs[.series]?.value,
            frameRoutes: envelope.frameRoutes,
            browseLayout: library.defaultLayout.shellLayout,
            collectionLayout: envelope.collectionLayout,
            libraries: library.shellLibraryViews(),
            viewports: mergedViewports(envelope.viewports),
            layoutVisits: envelope.layoutVisits,
            searchQuery: search?.state.query ?? envelope.searchQuery,
            searchResultTab: search?.state.tab.envelopeName ?? envelope.searchResultTab))
    }

    /// One recency order shared with the other slices' viewports (the
    /// envelope keeps the newest 32 by position): Browse entries already in
    /// the envelope keep their place unless recorded since the last snapshot;
    /// new and refreshed ones go last. So Browse's own 32 never push out a
    /// newer anchor another slice recorded.
    private func mergedViewports(_ current: [ShellViewport]) -> [ShellViewport] {
        let ours = viewports.shellViewports
        let refreshed = viewports.keys(recordedAfter: mergedThrough)
        mergedThrough = viewports.mark
        var merged: [ShellViewport] = []
        for viewport in current {
            guard BrowseViewportRetention.owns(viewport.key) else {
                merged.append(viewport)
                continue
            }
            if !refreshed.contains(viewport.key), let kept = ours.first(where: { $0.key == viewport.key }) {
                merged.append(kept)
            }
        }
        // A Browse entry the envelope already dropped (the 32 bound) stays out
        // unless it was recorded again since.
        let placed = Set(merged.map(\.key))
        return merged + ours.filter { !placed.contains($0.key) && refreshed.contains($0.key) }
    }

    /// Adopts Browse's fields of an envelope the shell decoded for the bound
    /// identity (after `bind`; the shell admits its envelope once its restore
    /// reads finish). The destinations read again with the adopted state.
    public func adopt(_ envelope: ShellEnvelope) {
        viewports.adopt(envelope.viewports.filter { BrowseViewportRetention.owns($0.key) })
        mergedThrough = viewports.mark
        library.adopt(tab: envelope.tab, movieLibraryID: envelope.movieLibraryId,
                      seriesLibraryID: envelope.seriesLibraryId, layout: envelope.browseLayout,
                      views: envelope.libraries)
        search?.adopt(query: envelope.searchQuery, tabName: envelope.searchResultTab)
        bindingRevision &+= 1
    }
}

/// The account and server Browse's state belongs to: the part of an
/// `Authority` that a new session epoch or corpus revision keeps.
struct BrowseOwner: Hashable, Sendable {
    let server: ServerKey
    let account: AccountKey

    init(_ authority: Authority) {
        server = authority.server
        account = authority.account
    }
}
