package com.ferrex.android.core.browse

import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.MovieLibraryAccessor
import com.ferrex.android.core.library.cacheHealthSummary
import com.ferrex.android.core.library.RetryClassification
import com.ferrex.android.core.library.SeriesLibraryAccessor
import com.ferrex.android.core.library.toJavaUuidOrNull
import com.ferrex.android.core.library.toUuidString
import ferrex.media.MovieReference
import ferrex.media.SeriesReference

enum class BrowseMediaType(val routeValue: String, val displayName: String) {
    Movie("movie", "Movie"),
    Series("series", "Series"),
    Season("season", "Season"),
    Episode("episode", "Episode"),
    Unknown("unknown", "Media"),
    ;

    companion object {
        fun fromApi(value: String?): BrowseMediaType = when (value?.trim()?.lowercase()) {
            "movie" -> Movie
            "series" -> Series
            "season" -> Season
            "episode" -> Episode
            else -> Unknown
        }
    }
}

enum class BrowseSourceSurface(val routeValue: String) {
    HomeContinueWatching("home_continue_watching"),
    HomeShelf("home_shelf"),
    LibraryGrid("library_grid"),
    Search("search"),
}

data class MediaRouteArgs(
    val mediaType: BrowseMediaType,
    val mediaId: String,
    val libraryId: String?,
    val sourceSurface: BrowseSourceSurface,
    val seriesId: String? = null,
    val selectedSeasonId: String? = null,
    val selectedEpisodeId: String? = null,
    val navigateUp: Boolean = false,
    val replaceEpisode: Boolean = false,
) {
    val stableKey: String = listOfNotNull(mediaType.routeValue, mediaId, libraryId, sourceSurface.routeValue, selectedSeasonId, selectedEpisodeId).joinToString(":")

    fun toRouteString(): String = buildString {
        append("media/")
        append(mediaType.routeValue)
        append('/')
        append(mediaId)
        append("?source=")
        append(sourceSurface.routeValue)
        libraryId?.let { append("&libraryId="); append(it) }
        seriesId?.let { append("&seriesId="); append(it) }
        selectedSeasonId?.let { append("&seasonId="); append(it) }
        selectedEpisodeId?.let { append("&episodeId="); append(it) }
    }
}

data class LibraryMediaCard(
    val stableKey: String,
    val title: String,
    val subtitle: String,
    val libraryName: String,
    val route: MediaRouteArgs,
    val imageKey: ImageRequestKey?,
    val publicFallbackPath: String?,
    val releaseDate: String?,
    val secondarySortMillis: Long? = null,
    val backdropKey: ImageRequestKey? = null,
    val backdropFallbackPath: String? = null,
    /** Only the admitted Browse order supplies this. Never part of the media identity. */
    val cardSort: com.ferrex.connectivity.CatalogCardSort? = null,
)

data class HomeShelf(
    val title: String,
    val subtitle: String,
    val previewLimit: Int,
    val fullItemCount: Int,
    val items: List<LibraryMediaCard>,
) {
    val limitCopy: String = if (fullItemCount > items.size) {
        "Shelf preview limit ${items.size} of $fullItemCount. Open the Library tab for every cached item."
    } else {
        "Showing all $fullItemCount cached item(s); no shelf cap applied."
    }
}

data class LibraryStatusCopy(
    val title: String,
    val detail: String,
    val isStale: Boolean = false,
    val isRecoverableError: Boolean = false,
)

data class LibraryRecoveryActionVisibility(
    val retry: Boolean,
    val clearSelectedCache: Boolean,
    val changeServer: Boolean,
    val resetConnection: Boolean,
)

data class LibraryRetryTargetPlan(
    val label: String,
    val libraries: List<LibraryInfo>,
)

object LibraryRecoveryActionKeys {
    const val RetrySelected = "sync-selected"
    const val RetryAll = "retry-all"
    const val RetryCacheSync = "retry-cache-sync"
    const val ClearSelectedCache = "clear-selected-cache"
    const val ClearAllCache = "clear-all-cache"
    const val ChangeServer = "change-server"
    const val ResetConnection = "reset-connection"
    const val Diagnostics = "diagnostics"
}

enum class HomeLibraryTab(val label: String) {
    Movies("Movies"),
    Series("Series"),
}

enum class MovieSortMode(
    val label: String,
    val endpointSort: String,
    val endpointOrder: String,
) {
    TitleAsc("Title A-Z", "title", "asc"),
    ReleaseDateDesc("Release date", "release_date", "desc"),
    RecentlyAddedDesc("Recently added", "date_added", "desc"),
    RatingDesc("Rating", "rating", "desc"),
}

enum class MovieFilterMode(val label: String) {
    All("All movies"),
    HighRated("Rating 7+"),
}

enum class SeriesSortMode(val label: String, val endpointSort: String, val endpointOrder: String) {
    TitleAsc("Title A-Z", "title", "ascending"),
    FirstAirDateDesc("First aired", "release_date", "descending"),
    RecentlyAddedDesc("Recently added", "date_added", "descending"),
    RatingDesc("Rating", "rating", "descending"),
}

enum class SeriesFilterMode(val label: String) {
    All("All series"),
    HighRated("Rating 7+"),
}

data class IndexedMovieCards(
    val cards: List<LibraryMediaCard>,
    val invalidIndexCount: Int,
    val appendedMissingCount: Int,
)

object LibraryBrowseModels {
    const val DEFAULT_HOME_SHELF_PREVIEW_LIMIT = 12

    fun movieGridCards(movieLibrary: CachedMovieLibrary, backdropSize: BackdropImageSize? = null): List<LibraryMediaCard> =
        movieGridCards(movieLibrary.library, movieLibrary.accessor, backdropSize)

    fun movieGridCards(library: LibraryInfo, accessor: MovieLibraryAccessor, backdropSize: BackdropImageSize? = null): List<LibraryMediaCard> = buildList {
        for (index in 0 until accessor.movieCount) {
            accessor.movieAt(index)?.let { add(movieCard(library, it, backdropSize)) }
        }
    }

    fun movieCard(library: LibraryInfo, movie: MovieReference, backdropSize: BackdropImageSize? = null): LibraryMediaCard {
        val details = movie.details
        val mediaId = movie.id.toUuidString()
        val libraryId = runCatching { movie.libraryId.toUuidString() }.getOrDefault(library.id)
        val releaseDate = details?.releaseDate?.takeIf { it.isNotBlank() }
        val imageKey = details?.primaryPosterIid?.toUuidString()?.validUuidOrNull()?.let {
            ImageRequestKey(it, BrowseImageCategory.Poster)
        }
        val backdropKey = details?.primaryBackdropIid?.toUuidString()?.validUuidOrNull()?.let {
            ImageRequestKey(it, BrowseImageCategory.Backdrop, backdropSize)
        }
        return LibraryMediaCard(
            stableKey = "movie:$libraryId:$mediaId",
            title = movie.title,
            subtitle = movieSubtitle(releaseDate, details?.runtime?.toInt()),
            libraryName = library.name,
            route = MediaRouteArgs(
                mediaType = BrowseMediaType.Movie,
                mediaId = mediaId,
                libraryId = libraryId,
                sourceSurface = BrowseSourceSurface.LibraryGrid,
            ),
            imageKey = imageKey,
            publicFallbackPath = details?.posterPath,
            releaseDate = releaseDate,
            backdropKey = backdropKey,
            backdropFallbackPath = details?.backdropPath,
        )
    }

    fun seriesGridCards(seriesLibrary: CachedSeriesLibrary, backdropSize: BackdropImageSize? = null): List<LibraryMediaCard> =
        seriesGridCards(seriesLibrary.library, seriesLibrary.accessor, backdropSize)

    fun seriesGridCards(library: LibraryInfo, accessor: SeriesLibraryAccessor, backdropSize: BackdropImageSize? = null): List<LibraryMediaCard> = buildList {
        for (index in 0 until accessor.seriesReferenceCount) {
            accessor.seriesAt(index)?.let { add(seriesCard(library, it, backdropSize)) }
        }
    }

    fun seriesCard(library: LibraryInfo, series: SeriesReference, backdropSize: BackdropImageSize? = null): LibraryMediaCard {
        val details = series.details
        val mediaId = series.id.toUuidString()
        val libraryId = runCatching { series.libraryId.toUuidString() }.getOrDefault(library.id)
        val firstAirDate = details?.firstAirDate?.takeIf { it.isNotBlank() }
        val imageKey = details?.primaryPosterIid?.toUuidString()?.validUuidOrNull()?.let {
            ImageRequestKey(it, BrowseImageCategory.Poster)
        }
        val backdropKey = details?.primaryBackdropIid?.toUuidString()?.validUuidOrNull()?.let {
            ImageRequestKey(it, BrowseImageCategory.Backdrop, backdropSize)
        }
        return LibraryMediaCard(
            stableKey = "series:$libraryId:$mediaId",
            title = series.title,
            subtitle = seriesSubtitle(firstAirDate, details?.availableEpisodes?.toInt()),
            libraryName = library.name,
            route = MediaRouteArgs(
                mediaType = BrowseMediaType.Series,
                mediaId = mediaId,
                libraryId = libraryId,
                sourceSurface = BrowseSourceSurface.LibraryGrid,
            ),
            imageKey = imageKey,
            publicFallbackPath = details?.posterPath,
            releaseDate = firstAirDate,
            secondarySortMillis = series.discoveredAt?.millis ?: series.createdAt?.millis,
            backdropKey = backdropKey,
            backdropFallbackPath = details?.backdropPath,
        )
    }

    fun homeShelves(
        movieLibraries: List<CachedMovieLibrary>,
        seriesLibraries: List<CachedSeriesLibrary>,
        previewLimit: Int = DEFAULT_HOME_SHELF_PREVIEW_LIMIT,
    ): List<HomeShelf> {
        val movieCards = movieLibraries.flatMap(::movieGridCards)
        val seriesCards = seriesLibraries.flatMap(::seriesGridCards)
        return buildList {
            movieCards.sortedByDescending { it.releaseDate.orEmpty() }.takeIf { it.isNotEmpty() }?.let { sorted ->
                add(
                    HomeShelf(
                        title = "Recently released movies",
                        subtitle = "Local shelf from cached complete movie batches; not backend discovery.",
                        previewLimit = previewLimit,
                        fullItemCount = sorted.size,
                        items = sorted.take(previewLimit).map { it.forSurface(BrowseSourceSurface.HomeShelf) },
                    ),
                )
            }
            seriesCards.sortedWith(
                compareByDescending<LibraryMediaCard> { it.releaseDate.orEmpty() }
                    .thenByDescending { it.secondarySortMillis ?: 0L },
            ).takeIf { it.isNotEmpty() }?.let { sorted ->
                add(
                    HomeShelf(
                        title = "Recently aired series",
                        subtitle = "Local shelf from cached complete series bundles; not backend discovery.",
                        previewLimit = previewLimit,
                        fullItemCount = sorted.size,
                        items = sorted.take(previewLimit).map { it.forSurface(BrowseSourceSurface.HomeShelf) },
                    ),
                )
            }
        }
    }

    fun applyMovieIndices(
        cards: List<LibraryMediaCard>,
        indices: List<Int>,
        appendMissing: Boolean,
    ): IndexedMovieCards {
        val seen = LinkedHashSet<String>()
        var invalid = 0
        val indexed = buildList {
            indices.distinct().forEach { index ->
                val card = cards.getOrNull(index)
                if (card == null) {
                    invalid += 1
                } else if (seen.add(card.stableKey)) {
                    add(card)
                }
            }
        }
        if (!appendMissing) {
            return IndexedMovieCards(indexed, invalid, appendedMissingCount = 0)
        }
        val missing = cards.filter { it.stableKey !in seen }
        return IndexedMovieCards(indexed + missing, invalid, appendedMissingCount = missing.size)
    }

    fun libraryStatusCopy(freshness: LibraryFreshness): LibraryStatusCopy = when (freshness) {
        LibraryFreshness.Empty -> LibraryStatusCopy(
            title = "Library cache is empty",
            detail = "${freshness.cacheHealthSummary()} Retry to sync libraries, or change server/reset connection if this server is wrong.",
        )
        LibraryFreshness.Syncing -> LibraryStatusCopy(
            title = "Syncing library cache",
            detail = "${freshness.cacheHealthSummary()} Movies and series remain usable while cached payloads update.",
        )
        is LibraryFreshness.Fresh -> LibraryStatusCopy(
            title = "Library cache is fresh",
            detail = "${freshness.cacheHealthSummary()} Available for this server and user.",
        )
        is LibraryFreshness.StaleOffline -> LibraryStatusCopy(
            title = "Stale/offline library cache",
            detail = "${freshness.cacheHealthSummary()} Reason: ${freshness.message}",
            isStale = true,
        )
        is LibraryFreshness.SeriesCacheIncomplete -> LibraryStatusCopy(
            title = when { freshness.syncInProgress -> "Loading series cache"; freshness.paused -> "Series sync paused"; else -> "Series cache is incomplete" },
            detail = "${freshness.cacheHealthSummary()} " + if (freshness.syncInProgress) freshness.message else "Retry continues the selected series library repair without clearing app data. Reason: ${freshness.message}",
            isStale = !freshness.syncInProgress && !freshness.paused,
        )
        is LibraryFreshness.CorruptRebuilding -> LibraryStatusCopy(
            title = "Corrupt cache needs rebuild",
            detail = "${freshness.cacheHealthSummary()} ${freshness.message}",
            isRecoverableError = true,
        )
        is LibraryFreshness.ErrorRetryable -> LibraryStatusCopy(
            title = if (freshness.classification == RetryClassification.AuthRequired) "Library sync needs sign-in" else "Library sync failed",
            detail = "${freshness.cacheHealthSummary()} ${freshness.message}",
            isRecoverableError = true,
        )
    }

    fun recoveryActionVisibility(selectedLibraryId: String?): LibraryRecoveryActionVisibility = LibraryRecoveryActionVisibility(
        retry = true,
        clearSelectedCache = selectedLibraryId != null,
        changeServer = true,
        resetConnection = true,
    )

    fun retryAllTargetPlan(tab: HomeLibraryTab, libraries: List<LibraryInfo>): LibraryRetryTargetPlan {
        val kind = when (tab) {
            HomeLibraryTab.Movies -> LibraryKind.Movies
            HomeLibraryTab.Series -> LibraryKind.Series
        }
        val activeTypeLibraries = libraries.filter { it.kind == kind }
        val label = "Retry all ${tab.label.lowercase()} libraries"
        return LibraryRetryTargetPlan(label = label, libraries = activeTypeLibraries)
    }

    fun recoveryActionKeys(selectedLibraryId: String?, includeRetryAll: Boolean): List<String> = buildList {
        add(LibraryRecoveryActionKeys.RetrySelected)
        if (includeRetryAll) add(LibraryRecoveryActionKeys.RetryAll)
        if (selectedLibraryId != null) add(LibraryRecoveryActionKeys.ClearSelectedCache)
        add(LibraryRecoveryActionKeys.ClearAllCache)
        add(LibraryRecoveryActionKeys.ChangeServer)
        add(LibraryRecoveryActionKeys.ResetConnection)
        add(LibraryRecoveryActionKeys.Diagnostics)
    }

    fun unsupportedSeriesControlsCopy(): String =
        "Series sort and filters are disabled because the current index endpoints only support movie libraries. The full cached series grid remains available."

    private fun LibraryMediaCard.forSurface(surface: BrowseSourceSurface): LibraryMediaCard = copy(
        route = route.copy(sourceSurface = surface),
        stableKey = "${route.mediaType.routeValue}:${route.libraryId}:${route.mediaId}:${surface.routeValue}",
    )

    private fun movieSubtitle(releaseDate: String?, runtimeMinutes: Int?): String = buildList {
        releaseDate?.takeIf { it.length >= 4 }?.let { add(it.take(4)) }
        runtimeMinutes?.takeIf { it > 0 }?.let { add("${it} min") }
    }.ifEmpty { listOf("Movie") }.joinToString(" • ")

    private fun seriesSubtitle(firstAirDate: String?, episodes: Int?): String = buildList {
        firstAirDate?.takeIf { it.length >= 4 }?.let { add(it.take(4)) }
        episodes?.takeIf { it > 0 }?.let { add("$it episode(s)") }
    }.ifEmpty { listOf("Series") }.joinToString(" • ")

    private fun String.validUuidOrNull(): String? = takeIf { it.toJavaUuidOrNull() != null }
}
