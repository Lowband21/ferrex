import Observation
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
    /// The bound authority; nil while signed out.
    public private(set) var authority: Authority?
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
    /// while ready, nil otherwise). Another account or server starts over and
    /// forgets retained viewports; a new epoch of the same one keeps them.
    public func bind(_ authority: Authority?) {
        guard authority != self.authority else { return }
        let previous = self.authority
        self.authority = authority
        if authority == nil || previous?.account != authority?.account || previous?.server != authority?.server {
            viewports.removeAll()
        }
        library.bind(authority)
        home?.bind(authority)
        search?.bind(authority)
        bindingRevision &+= 1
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
            viewports: envelope.viewports.filter { !BrowseViewportRetention.owns($0.key) } + viewports.shellViewports,
            layoutVisits: envelope.layoutVisits,
            searchQuery: search?.state.query ?? envelope.searchQuery,
            searchResultTab: search?.state.tab.envelopeName ?? envelope.searchResultTab))
    }

    /// Adopts Browse's fields of an envelope the shell decoded for the bound
    /// identity (after `bind`; the shell admits its envelope once its restore
    /// reads finish). The destinations read again with the adopted state.
    public func adopt(_ envelope: ShellEnvelope) {
        viewports.adopt(envelope.viewports.filter { BrowseViewportRetention.owns($0.key) })
        library.adopt(tab: envelope.tab, movieLibraryID: envelope.movieLibraryId,
                      seriesLibraryID: envelope.seriesLibraryId, layout: envelope.browseLayout,
                      views: envelope.libraries)
        search?.adopt(query: envelope.searchQuery, tabName: envelope.searchResultTab)
        bindingRevision &+= 1
    }
}
