package com.ferrex.android.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.browse.MovieFilterMode
import com.ferrex.android.core.browse.MovieSortMode
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.playback.PlaybackRouteContract

/** View-lifetime route owner. Network, Back policy and playback remain with the shell. */
internal class PhoneRouteState(
    private val selectedDestinationState: MutableState<PhoneShellDestination> = mutableStateOf(PhoneShellDestination.Home),
    private val selectedTabState: MutableState<HomeLibraryTab> = mutableStateOf(HomeLibraryTab.Movies),
    private val selectedMovieLibraryIdState: MutableState<String?> = mutableStateOf(null),
    private val selectedSeriesLibraryIdState: MutableState<String?> = mutableStateOf(null),
    private val movieSortState: MutableState<MovieSortMode> = mutableStateOf(MovieSortMode.TitleAsc),
    private val movieFilterState: MutableState<MovieFilterMode> = mutableStateOf(MovieFilterMode.All),
    private val selectedDetailRouteState: MutableState<MediaRouteArgs?> = mutableStateOf(null),
    private val activePlaybackContractState: MutableState<PlaybackRouteContract?> = mutableStateOf(null),
) {
    val selectedDestination: PhoneShellDestination get() = selectedDestinationState.value
    fun selectDestination(value: PhoneShellDestination) { selectedDestinationState.value = value }

    val selectedTab: HomeLibraryTab get() = selectedTabState.value
    fun selectTab(value: HomeLibraryTab) { selectedTabState.value = value }

    val selectedMovieLibraryId: String? get() = selectedMovieLibraryIdState.value
    fun selectMovieLibrary(value: String?) { selectedMovieLibraryIdState.value = value }

    val selectedSeriesLibraryId: String? get() = selectedSeriesLibraryIdState.value
    fun selectSeriesLibrary(value: String?) { selectedSeriesLibraryIdState.value = value }

    val movieSort: MovieSortMode get() = movieSortState.value
    fun selectMovieSort(value: MovieSortMode) { movieSortState.value = value }

    val movieFilter: MovieFilterMode get() = movieFilterState.value
    fun selectMovieFilter(value: MovieFilterMode) { movieFilterState.value = value }

    val selectedDetailRoute: MediaRouteArgs? get() = selectedDetailRouteState.value
    fun selectDetail(value: MediaRouteArgs?) { selectedDetailRouteState.value = value }

    val activePlaybackContract: PlaybackRouteContract? get() = activePlaybackContractState.value
    fun selectPlayback(value: PlaybackRouteContract?) { activePlaybackContractState.value = value }
}

/** Keep the existing individual saveable values, defaults, codecs and scope lifetime. */
@Composable
internal fun rememberPhoneRouteState(routePersistenceScope: String): PhoneRouteState {
    val selectedDestinationState = rememberSaveable(
        routePersistenceScope,
        stateSaver = enumNameSaver(PhoneShellDestination.entries, PhoneShellDestination.Home),
    ) { mutableStateOf(PhoneShellDestination.Home) }
    val selectedTabState = rememberSaveable(
        routePersistenceScope,
        stateSaver = enumNameSaver(HomeLibraryTab.entries, HomeLibraryTab.Movies),
    ) { mutableStateOf(HomeLibraryTab.Movies) }
    val selectedMovieLibraryIdState = rememberSaveable(routePersistenceScope) { mutableStateOf<String?>(null) }
    val selectedSeriesLibraryIdState = rememberSaveable(routePersistenceScope) { mutableStateOf<String?>(null) }
    val movieSortState = rememberSaveable(
        routePersistenceScope,
        stateSaver = enumNameSaver(MovieSortMode.entries, MovieSortMode.TitleAsc),
    ) { mutableStateOf(MovieSortMode.TitleAsc) }
    val movieFilterState = rememberSaveable(
        routePersistenceScope,
        stateSaver = enumNameSaver(MovieFilterMode.entries, MovieFilterMode.All),
    ) { mutableStateOf(MovieFilterMode.All) }
    val selectedDetailRouteState = rememberSaveable(routePersistenceScope, stateSaver = MediaRouteArgsSaver) {
        mutableStateOf<MediaRouteArgs?>(null)
    }
    val activePlaybackContractState = rememberSaveable(routePersistenceScope, stateSaver = PlaybackRouteContractSaver) {
        mutableStateOf<PlaybackRouteContract?>(null)
    }
    return remember(
        selectedDestinationState,
        selectedTabState,
        selectedMovieLibraryIdState,
        selectedSeriesLibraryIdState,
        movieSortState,
        movieFilterState,
        selectedDetailRouteState,
        activePlaybackContractState,
    ) {
        PhoneRouteState(
            selectedDestinationState = selectedDestinationState,
            selectedTabState = selectedTabState,
            selectedMovieLibraryIdState = selectedMovieLibraryIdState,
            selectedSeriesLibraryIdState = selectedSeriesLibraryIdState,
            movieSortState = movieSortState,
            movieFilterState = movieFilterState,
            selectedDetailRouteState = selectedDetailRouteState,
            activePlaybackContractState = activePlaybackContractState,
        )
    }
}
