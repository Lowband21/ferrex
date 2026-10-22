package com.ferrex.android.navigation

import androidx.compose.runtime.*
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.search.PhoneSearchResultTab

/** Consumed facade; executable playback belongs only to the live Activity session. */
internal class PhoneRouteState(
    private val read: () -> PhoneShellRestoreEnvelope,
    private val change: ((PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope) -> Unit,
    private val activePlaybackContractState: MutableState<PlaybackRouteContract?>,
    private val readPlayback: () -> PlaybackRouteContract? = { activePlaybackContractState.value },
    private val changePlayback: (PlaybackRouteContract?) -> Unit = { activePlaybackContractState.value = it },
    private val playbackAllowed: () -> Boolean = { true },
    private val playbackAlreadyInstalled: (PlaybackRouteContract) -> Boolean = { false },
    private val detailAction: (MediaRouteArgs?) -> Unit = { route -> change { it.copy(detail = route?.let(MediaRoutePersistence::encode), detailCallers = emptyList()) } },
    private val nestedDetailAction: (MediaRouteArgs) -> Unit = { route -> change { old ->
        if (old.detailRoute == route) old else old.copy(detail = MediaRoutePersistence.encode(route),
            detailCallers = (old.detailCallers + listOfNotNull(old.detail)).takeLast(8)) } },
    private val detailBackAction: () -> Unit = { change { old -> old.copy(detail = old.detailCallers.lastOrNull(), detailCallers = old.detailCallers.dropLast(1)) } },
    private val libraryAction: (String?, HomeLibraryTab) -> Unit = { id, tab ->
        change { if (tab == HomeLibraryTab.Movies) it.copy(movieLibraryId = id, tab = tab.name) else it.copy(seriesLibraryId = id, tab = tab.name) }
    },
    private val detailVisitState: MutableState<Any> = mutableStateOf(Any()),
    private val readDetailVisit: () -> Any = { detailVisitState.value },
) {
    val selectedDestination get() = read().selectedDestination
    fun selectDestination(value: PhoneShellDestination) {
        val previous = selectedDestination
        change { it.copy(destination = value.name, detailCallers = if (it.destination == value.name) it.detailCallers else emptyList()) }
        if (previous != selectedDestination) detailVisitState.value = Any()
    }
    val searchQuery get() = read().searchQuery
    fun changeSearchQuery(value: String) = change { it.copy(searchQuery = value) }
    val selectedSearchResultTab get() = read().selectedSearchResultTab
    fun selectSearchResultTab(value: PhoneSearchResultTab) = change { it.copy(searchResultTab = value.name) }
    val selectedTab get() = read().selectedTab
    fun selectTab(value: HomeLibraryTab) = change { it.copy(tab = value.name) }
    val selectedMovieLibraryId get() = read().movieLibraryId
    fun selectMovieLibrary(value: String?) = libraryAction(value, HomeLibraryTab.Movies)
    val selectedSeriesLibraryId get() = read().seriesLibraryId
    fun selectSeriesLibrary(value: String?) = libraryAction(value, HomeLibraryTab.Series)
    fun reconcileLibraries(libraries: List<com.ferrex.android.core.library.LibraryInfo>) = change { it.withConcreteLibraries(libraries) }
    val selectedView get() = read().selectedView
    fun selectBrowseLayout(value: String) = change { it.updateLibraryView(it.selectedTab) { view -> view.copy(layout = value) } }
    val movieSort get() = read().movieView?.sort?.let(MovieSortMode::valueOf) ?: MovieSortMode.TitleAsc
    val movieFilter get() = read().movieView?.filter?.let(MovieFilterMode::valueOf) ?: MovieFilterMode.All
    fun selectMovieSort(value: MovieSortMode) = changeMovieView { it.copy(sort = value.name, browse = null) }
    fun selectMovieFilter(value: MovieFilterMode) = changeMovieView { it.copy(filter = value.name, browse = null) }
    val seriesSort get() = read().seriesView?.sort?.let(SeriesSortMode::valueOf) ?: SeriesSortMode.TitleAsc
    val seriesFilter get() = read().seriesView?.filter?.let(SeriesFilterMode::valueOf) ?: SeriesFilterMode.All
    fun selectSeriesSort(value: SeriesSortMode) = change { it.updateLibraryView(HomeLibraryTab.Series) { view -> view.copy(sort = value.name, browse = null) } }
    fun selectSeriesFilter(value: SeriesFilterMode) = change { it.updateLibraryView(HomeLibraryTab.Series) { view -> view.copy(filter = value.name, browse = null) } }
    val movieBrowse get() = read().movieView?.browse ?: LibraryBrowseSelection(LibraryBrowseQuery.from(movieSort, movieFilter))
    val seriesBrowse get() = read().seriesView?.browse ?: LibraryBrowseSelection(LibraryBrowseQuery.from(seriesSort, seriesFilter))
    val movieQuery get() = movieBrowse.applied
    val seriesQuery get() = seriesBrowse.applied
    fun retainMovieBrowse(libraryId: String, value: LibraryBrowseSelection) = retainBrowse(HomeLibraryTab.Movies, libraryId, value)
    fun retainSeriesBrowse(libraryId: String, value: LibraryBrowseSelection) = retainBrowse(HomeLibraryTab.Series, libraryId, value)
    private fun retainBrowse(tab: HomeLibraryTab, libraryId: String, value: LibraryBrowseSelection): Boolean {
        val selection = runCatching { value.canonical() }.getOrNull() ?: return false
        if (libraryId.isBlank() || libraryId.length > 2048) return false
        change { old ->
            val view = old.libraries.lastOrNull { it.libraryId == libraryId && it.tab == tab.name } ?: PhoneLibraryView(libraryId, tab.name)
            old.copy(libraries = old.libraries.filterNot { it.libraryId == libraryId && it.tab == tab.name } + view.copy(browse = selection))
        }
        return true
    }
    private fun changeMovieView(update: (PhoneLibraryView) -> PhoneLibraryView) = change { old ->
        val id = old.movieLibraryId
        if (id == null) old else {
            val view = update(old.movieView ?: PhoneLibraryView(id, HomeLibraryTab.Movies.name))
            old.copy(libraries = old.libraries.filterNot { it.libraryId == id && it.tab == view.tab } + view)
        }
    }
    val selectedDetailRoute get() = read().detailRoute
    val selectedDetailCaller get() = read().detailCallers.lastOrNull()?.let(MediaRoutePersistence::decode)
    /** Process-only identity of this visit; reopening an equal route cannot revive an old Play. */
    val selectedDetailVisit get() = readDetailVisit()
    fun selectDetail(value: MediaRouteArgs?) {
        val previous = selectedDetailRoute
        detailAction(value)
        if (previous != selectedDetailRoute) detailVisitState.value = Any()
    }
    fun openNestedDetail(value: MediaRouteArgs) {
        val previous = selectedDetailRoute
        nestedDetailAction(value)
        if (previous != selectedDetailRoute) detailVisitState.value = Any()
    }
    fun backFromDetail() {
        val previous = selectedDetailRoute
        detailBackAction()
        if (previous != selectedDetailRoute) detailVisitState.value = Any()
    }
    fun captureDetailCaller(): () -> Boolean {
        val visit = selectedDetailVisit
        val detail = selectedDetailRoute
        val destination = selectedDestination
        return { selectedDetailVisit === visit && selectedDetailRoute == detail &&
            selectedDestination == destination && activePlaybackContract == null }
    }
    val activePlaybackContract get() = readPlayback()
    fun selectPlayback(value: PlaybackRouteContract?) {
        if (value == null || playbackAllowed() && !playbackAlreadyInstalled(value)) changePlayback(value)
    }
}

/** An explicit Play may enter its own Details visit, without admitting an unrelated navigation.
 * The original authorization/destination predicate is retained across the handoff. */
internal class PhoneDetailPlayEntry private constructor(
    private val routes: PhoneRouteState, private val caller: () -> Boolean,
    private val authorized: () -> Boolean,
) {
    fun current() = caller() && authorized()
    fun enter(route: MediaRouteArgs): PhoneDetailPlayEntry? {
        if (!current()) return null
        routes.selectDetail(route)
        if (routes.selectedDetailRoute != route) return null
        return PhoneDetailPlayEntry(routes, routes.captureDetailCaller(), authorized)
    }
    companion object {
        fun capture(routes: PhoneRouteState, authorized: () -> Boolean) =
            PhoneDetailPlayEntry(routes, routes.captureDetailCaller(), authorized)
    }
}

@Composable
internal fun rememberPhoneRouteState(
    session: SessionState.Authenticated,
    routePersistenceScope: String,
    owner: PhoneShellViewModel?,
    playbackOwner: com.ferrex.android.ui.player.PlaybackSessionViewModel? = null,
): PhoneRouteState {
    val empty = remember(session.serverUrl, session.user.id, session.loginGeneration) {
        PhoneShellRestoreEnvelope(RouteRestoreIdentity(ServerCacheScope.canonicalizeServerUrl(session.serverUrl),
            session.user.id, session.loginGeneration.orEmpty(), ""))
    }
    // Existing direct QA consumers have no Activity owner. They use this same facade in memory only.
    val preview = remember(routePersistenceScope) { mutableStateOf(empty) }
    // No saved executable route is consumed on cold construction, even in a surviving application runtime.
    val playback = remember(routePersistenceScope) { mutableStateOf<PlaybackRouteContract?>(null) }
    val detailVisit = remember(routePersistenceScope) { mutableStateOf<Any>(Any()) }
    val launchId = playbackOwner?.launchId
    val actionBinding = owner?.actionBinding()
    return remember(owner, preview, playback, empty, actionBinding, playbackOwner, launchId) {
        PhoneRouteState(
            read = { owner?.state ?: preview.value },
            change = { update -> if (owner != null) owner.dispatch(actionBinding) { owner.change(update) } else preview.value = update(preview.value).bounded() },
            activePlaybackContractState = playback,
            readPlayback = { playbackOwner?.activeRoute.takeIf { playbackOwner?.host?.remoteControlSelected != true } },
            changePlayback = { route ->
                if (route != null) playbackOwner?.launch(route, expectedSessionKey = session.sessionKey)
                else launchId?.let { playbackOwner?.finish(it) }
            },
            playbackAllowed = { owner == null || owner.accepts(actionBinding) },
            playbackAlreadyInstalled = { route -> playbackOwner != null && playbackOwner.activeRoute == route && playbackOwner.host.context != null },
            detailAction = { route ->
                if (owner != null) owner.dispatch(actionBinding) { owner.selectDetail(route) }
                else preview.value = preview.value.copy(detail = route?.let(MediaRoutePersistence::encode), detailCallers = emptyList())
            },
            nestedDetailAction = { route ->
                if (owner != null) owner.dispatch(actionBinding) { owner.openNestedDetail(route) }
                else preview.value = preview.value.let { old -> if (old.detailRoute == route) old else old.copy(
                    detail = MediaRoutePersistence.encode(route), detailCallers = (old.detailCallers + listOfNotNull(old.detail)).takeLast(8)) }
            },
            detailBackAction = {
                if (owner != null) owner.dispatch(actionBinding) { owner.backFromDetail() }
                else preview.value = preview.value.let { it.copy(detail = it.detailCallers.lastOrNull(), detailCallers = it.detailCallers.dropLast(1)) }
            },
            libraryAction = { id, tab ->
                if (owner != null) owner.dispatch(actionBinding) { owner.selectLibrary(id, tab) }
                else preview.value = if (tab == HomeLibraryTab.Movies) preview.value.copy(movieLibraryId = id, tab = tab.name)
                else preview.value.copy(seriesLibraryId = id, tab = tab.name)
            },
            detailVisitState = detailVisit,
            readDetailVisit = { owner?.detailVisit ?: detailVisit.value },
        )
    }
}
