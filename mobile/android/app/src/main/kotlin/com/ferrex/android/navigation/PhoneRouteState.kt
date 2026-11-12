package com.ferrex.android.navigation

import androidx.compose.runtime.*
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackPlace
import com.ferrex.android.core.search.PhoneSearchResultTab
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.CallerToken

/**
 * Consumed facade; executable playback belongs only to the live Activity session. Navigation
 * (destinations, frames, visits, caller tokens, the playback layer and Back) is the shared Rust
 * controller's, through [navigation]; the rest is the shell envelope's browse and search state.
 */
internal class PhoneRouteState(
    private val read: () -> PhoneShellRestoreEnvelope,
    private val change: ((PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope) -> Unit,
    internal val navigation: AndroidNavigation,
    private val readPlayback: () -> PlaybackRouteContract?,
    private val changePlayback: (PlaybackRouteContract?) -> Unit,
    private val playbackAllowed: () -> Boolean = { true },
    private val playbackAlreadyInstalled: (PlaybackRouteContract) -> Boolean = { false },
    private val admits: (MediaRouteArgs) -> Boolean = { true },
    private val libraryAction: (String?, HomeLibraryTab) -> Unit = { id, tab ->
        change { if (tab == HomeLibraryTab.Movies) it.copy(movieLibraryId = id, tab = tab.name) else it.copy(seriesLibraryId = id, tab = tab.name) }
    },
) {
    val selectedDestination get() = navigation.destination
    fun selectDestination(value: PhoneShellDestination) = navigation.selectDestination(value)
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
    val selectedDetailRoute get() = navigation.detailRoute
    val selectedDetailCaller get() = navigation.belowRoute
    /** The token for actions taken on the frame on top: a value, compared by [isCurrent] (I2). */
    val caller get() = navigation.caller
    fun isCurrent(token: CallerToken) = navigation.isCurrent(token)
    /** Opens [value]'s detail over the frame [caller] names; a late open opens nothing (I2). */
    fun openDetail(value: MediaRouteArgs, caller: CallerToken = navigation.caller): Boolean =
        admits(value) && navigation.openDetail(caller, value)
    /** Back to the current destination's root: the frames above it are dropped. */
    fun closeDetails() = navigation.selectDestination(selectedDestination)
    val activePlaybackContract get() = readPlayback()
    /** Installs playback admitted from the frame [caller] names (D15); a late admission installs nothing. */
    fun startPlayback(value: PlaybackRouteContract, caller: CallerToken): Boolean {
        if (!playbackAllowed()) return false
        val layer = navigation.playStarted(caller) ?: return false
        navigation.playbackInstalled(layer)
        if (!playbackAlreadyInstalled(value)) changePlayback(value)
        return true
    }
    /** Rehydrate a player over its logical caller after recents removal lost the shell envelope.
     * Native playback was already admitted through the ordinary owner; opening this layer never
     * launches it again. An admitted/restored navigation stack keeps its existing frames. */
    fun restorePlayerCaller(place: PlaybackPlace, playback: PlaybackRouteContract): Boolean {
        if (!playbackAllowed()) return false
        if (navigation.installedLayer != null) return true
        if (!navigation.restorePlaybackCallerFrame(place, playback) { tab, library ->
                if (tab == HomeLibraryTab.Movies) selectMovieLibrary(library) else selectSeriesLibrary(library)
                selectTab(tab)
            }) return false
        return startPlayback(playback, caller)
    }
    /** Ends the installed playback (the controller's StopPlayback, or leaving the session). */
    fun stopPlayback() = changePlayback(null)
}

/** The frame where Play was pressed (D15) and that press's authorization. Stopping playback returns
 * to that frame, not to a Details visit. */
internal class PhoneDetailPlayEntry(val caller: CallerToken, private val authorized: () -> Boolean) {
    fun current(routes: PhoneRouteState) = routes.isCurrent(caller) && authorized()
}

@Composable
internal fun rememberPhoneRouteState(
    session: SignedInSession,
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
    val previewNavigation = remember(routePersistenceScope) {
        AndroidNavigation().also { it.bind(Authority(session.user.id, ServerCacheScope.canonicalizeServerUrl(session.serverUrl), 1uL, 1uL)) }
    }
    val launchId = playbackOwner?.launchId
    val actionBinding = owner?.actionBinding()
    return remember(owner, preview, previewNavigation, empty, actionBinding, playbackOwner, launchId) {
        PhoneRouteState(
            read = { owner?.state ?: preview.value },
            change = { update -> if (owner != null) owner.dispatch(actionBinding) { owner.change(update) } else preview.value = update(preview.value).bounded() },
            navigation = owner?.navigation ?: previewNavigation,
            readPlayback = { playbackOwner?.activeRoute.takeIf { playbackOwner?.host?.remoteControlSelected != true } },
            changePlayback = { route ->
                if (route != null) playbackOwner?.launch(route, expectedSessionKey = session.sessionKey)
                else launchId?.let { playbackOwner?.finish(it) }
            },
            playbackAllowed = { owner == null || owner.accepts(actionBinding) },
            playbackAlreadyInstalled = { route -> playbackOwner != null && playbackOwner.activeRoute == route && playbackOwner.host.context != null },
            admits = { route -> owner == null || owner.accepts(actionBinding) && owner.admits(route) },
            libraryAction = { id, tab ->
                if (owner != null) owner.dispatch(actionBinding) { owner.selectLibrary(id, tab) }
                else preview.value = if (tab == HomeLibraryTab.Movies) preview.value.copy(movieLibraryId = id, tab = tab.name)
                else preview.value.copy(seriesLibraryId = id, tab = tab.name)
            },
        )
    }
}
