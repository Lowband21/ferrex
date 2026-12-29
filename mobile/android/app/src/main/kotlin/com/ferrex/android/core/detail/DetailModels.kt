package com.ferrex.android.core.detail

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.SeriesBundleAccessor
import com.ferrex.android.core.library.SeriesLibraryAccessor
import com.ferrex.android.core.library.toUuidString
import com.ferrex.android.core.playback.PlayIntentPolicy
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchNextEpisode
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchRepository
import com.ferrex.android.core.watch.WatchParentResumeDemand
import com.ferrex.android.core.watch.WatchParentResumeEpisode
import com.ferrex.android.core.watch.WatchParentResumeRead
import com.ferrex.android.core.watch.WatchEpisodeState
import com.ferrex.android.core.watch.WatchSeriesStatus
import com.ferrex.presentation.core.EpisodeRow
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.android.core.playback.episodeRowIndex
import com.ferrex.android.core.playback.episodeRowKey
import com.ferrex.android.core.playback.nextEpisodeOf
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.CoroutineStart
import ferrex.details.CastCredit as FlatCastCredit
import ferrex.details.CreditProfile as FlatCreditProfile
import ferrex.details.CrewCredit as FlatCrewCredit
import ferrex.details.EnhancedMovieDetails
import ferrex.details.EnhancedSeriesDetails
import ferrex.details.EpisodeDetails
import ferrex.details.RelatedMediaRef as FlatRelatedMediaRef
import ferrex.details.SeasonDetails
import ferrex.files.MediaFile
import ferrex.media.EpisodeReference
import ferrex.media.MovieReference
import ferrex.media.SeasonReference
import ferrex.media.SeriesReference

sealed interface DetailLoadResult {
    val route: MediaRouteArgs

    data class Movie(
        override val route: MediaRouteArgs,
        val detail: MovieDetail,
    ) : DetailLoadResult

    data class Series(
        override val route: MediaRouteArgs,
        val detail: SeriesBundleDetail,
    ) : DetailLoadResult

    data class Season(
        override val route: MediaRouteArgs,
        val series: SeriesDetail?,
        val season: SeasonDetail,
        val episodes: List<EpisodeDetail>,
    ) : DetailLoadResult

    data class Episode(
        override val route: MediaRouteArgs,
        val detail: EpisodeDetail,
        val parentSeries: SeriesDetail?,
        val siblingEpisodes: List<EpisodeDetail> = emptyList(),
        /** The episode rail itself stays scoped to this season. */
        val earlierSeasonAvailable: Boolean = false,
    ) : DetailLoadResult

    data class Missing(
        override val route: MediaRouteArgs,
        val title: String,
        val message: String,
        val selectedLibraryId: String?,
    ) : DetailLoadResult
}

data class DetailRecoveryActionVisibility(
    val back: Boolean = true,
    val retryCacheSync: Boolean = true,
    val clearSelectedCache: Boolean,
    val changeServer: Boolean = true,
    val resetConnection: Boolean = true,
)

data class DetailImageSet(
    val poster: ImageRequestKey? = null,
    val backdrop: ImageRequestKey? = null,
    val still: ImageRequestKey? = null,
    val posterFallbackPath: String? = null,
    val backdropFallbackPath: String? = null,
    val stillFallbackPath: String? = null,
) {
    val keys: Set<ImageRequestKey> = setOfNotNull(poster, backdrop, still)
}

data class DetailProfileImageSet(
    val profile: ImageRequestKey? = null,
    val profileFallbackPath: String? = null,
) {
    val keys: Set<ImageRequestKey> = setOfNotNull(profile)
}

data class DetailCastCredit(
    val personTmdbId: Long?,
    val personId: String?,
    val creditId: String?,
    val castId: Long?,
    val name: String,
    val originalName: String?,
    val character: String?,
    val order: Int,
    val gender: Int?,
    val knownForDepartment: String?,
    val profileImages: DetailProfileImageSet = DetailProfileImageSet(),
)

data class DetailCrewCredit(
    val personTmdbId: Long?,
    val personId: String?,
    val creditId: String?,
    val name: String,
    val job: String,
    val department: String,
    val gender: Int?,
    val knownForDepartment: String?,
    val originalName: String?,
    val profileImages: DetailProfileImageSet = DetailProfileImageSet(),
)

data class DetailRelatedMediaRef(
    val tmdbId: Long?,
    val title: String?,
)

data class MovieDetail(
    val id: String,
    val libraryId: String,
    val title: String,
    val overview: String?,
    val releaseDate: String?,
    val runtimeMinutes: Int?,
    val voteAverage: Float?,
    val voteCount: Int?,
    val contentRating: String?,
    val genres: List<String>,
    val tagline: String?,
    val status: String?,
    val tmdbId: Long?,
    val fileId: String?,
    val fileName: String?,
    val images: DetailImageSet,
    val cast: List<DetailCastCredit> = emptyList(),
    val crew: List<DetailCrewCredit> = emptyList(),
    val recommendations: List<DetailRelatedMediaRef> = emptyList(),
    val similar: List<DetailRelatedMediaRef> = emptyList(),
)

data class SeriesDetail(
    val id: String,
    val libraryId: String,
    val title: String,
    val overview: String?,
    val firstAirDate: String?,
    val lastAirDate: String?,
    val availableSeasons: Int?,
    val availableEpisodes: Int?,
    val numberOfSeasons: Int?,
    val numberOfEpisodes: Int?,
    val voteAverage: Float?,
    val voteCount: Int?,
    val contentRating: String?,
    val genres: List<String>,
    val tagline: String?,
    val status: String?,
    val inProduction: Boolean,
    val tmdbId: Long?,
    val images: DetailImageSet,
    val cast: List<DetailCastCredit> = emptyList(),
    val crew: List<DetailCrewCredit> = emptyList(),
    val recommendations: List<DetailRelatedMediaRef> = emptyList(),
    val similar: List<DetailRelatedMediaRef> = emptyList(),
)

data class SeasonDetail(
    val id: String,
    val seasonNumber: Int,
    val title: String,
    val overview: String?,
    val airDate: String?,
    val episodeCount: Int?,
    val runtimeMinutes: Int?,
    val images: DetailImageSet,
)

data class EpisodeDetail(
    val id: String,
    val libraryId: String,
    val seriesId: String,
    val seasonNumber: Int,
    val episodeNumber: Int,
    val title: String,
    val overview: String?,
    val airDate: String?,
    val runtimeMinutes: Int?,
    val tmdbSeriesId: Long?,
    val fileId: String?,
    val fileName: String?,
    val images: DetailImageSet,
    val guestStars: List<DetailCastCredit> = emptyList(),
    val crew: List<DetailCrewCredit> = emptyList(),
    val seasonId: String? = null,
) {
    val episodeKey: String = "S$seasonNumber:E$episodeNumber"
}

data class SeriesBundleDetail(
    val series: SeriesDetail,
    val seasons: List<SeasonDetail>,
    val episodesBySeason: Map<Int, List<EpisodeDetail>>,
    val episodesAvailability: EpisodesAvailability,
) {
    val episodes: List<EpisodeDetail> = episodesBySeason.values.flatten()
    val firstPlayableEpisode: EpisodeDetail? = episodes.firstOrNull { it.seasonNumber != 0 && it.playbackTargetId != null }
}

sealed interface EpisodesAvailability {
    data class Available(val episodeCount: Int) : EpisodesAvailability
    data class Unavailable(val message: String, val retryLabel: String = "Retry episodes") : EpisodesAvailability
}

val MovieDetail.playbackTargetId: String?
    get() = fileId

val EpisodeDetail.playbackTargetId: String?
    get() = fileId

fun seasonResumeDemand(route: MediaRouteArgs, episodes: List<EpisodeDetail>) = WatchParentResumeDemand(route,
    episodes.mapNotNull { episode -> episode.playbackTargetId?.let { target -> WatchParentResumeEpisode(episode.id, target, episode.libraryId) } })

/** One detail entry/read seam; the caller supplies its captured route/visit/authority predicate. */
suspend fun WatchRepository.refreshDetailProgress(
    result: DetailLoadResult?,
    stillCurrent: () -> Boolean = { true },
): WatchRepositoryState {
    if (!stillCurrent()) return state.value
    return when (result) {
        is DetailLoadResult.Movie -> refreshMediaProgress(result.detail.id, stillCurrent)
        is DetailLoadResult.Episode -> refreshMediaProgress(result.detail.id, stillCurrent)
        is DetailLoadResult.Series -> result.detail.series.let { refreshSeriesCopy(it.id, it.tmdbId, stillCurrent) }
        is DetailLoadResult.Season -> coroutineScope {
            val parent = async(start = CoroutineStart.UNDISPATCHED) { refreshParentResume(seasonResumeDemand(result.route, result.episodes), stillCurrent) }
            result.series?.let { refreshSeriesCopy(it.id, it.tmdbId, stillCurrent) }
            parent.await()
            state.value
        }
        is DetailLoadResult.Missing, null -> state.value
    }
}

object DetailRouteContracts {
    /**
     * A cold Details visit may have only a logical identity in its navigation route.
     * Carry the owner learned from the resolved detail into the playback route, while
     * retaining the caller's type, identity and source for the return journey.  The
     * playback admission layer still verifies this owner and the exact file against
     * current authorized metadata before issuing a viewing.
     */
    private fun playbackRoute(
        target: String,
        logicalId: String,
        type: BrowseMediaType,
        sourceRoute: MediaRouteArgs,
        owner: String,
        position: Double?,
        startOver: Boolean,
    ): PlaybackRouteContract? {
        if (owner.isBlank() || (sourceRoute.libraryId != null && sourceRoute.libraryId != owner)) return null
        return PlaybackRouteContract(
            targetMediaId = target,
            logicalMediaId = logicalId,
            mediaType = type,
            startPositionSeconds = position,
            startOver = startOver,
            sourceDetailRoute = sourceRoute.copy(libraryId = owner).toRouteString(),
        )
    }

    fun continuePlayback(result: DetailLoadResult, watchState: WatchRepositoryState): PlaybackRouteContract? = when (result) {
        is DetailLoadResult.Movie -> movieResume(result.detail, watchState.mediaProgress(result.detail.id), result.route)
            ?: movieServerResume(result.detail, result.route)
        is DetailLoadResult.Episode -> episodeResume(result.detail, watchState.mediaProgress(result.detail.id), result.route)
            ?: episodeServerResume(result.detail, result.route)
        is DetailLoadResult.Series -> seriesNext(
            series = result.detail,
            nextEpisode = result.detail.series.let { show ->
                watchState.seriesStatus(show.tmdbId, show.id)?.nextEpisode
                    ?: show.tmdbId?.takeIf { it > 0 }?.let { watchState.nextEpisodes[it] }
            },
            sourceRoute = result.route,
        ) ?: seriesStartOver(result.detail, result.route)
        is DetailLoadResult.Season -> seasonPlayback(result.route, result.episodes, watchState)
        is DetailLoadResult.Missing -> null
    }

    fun movieResume(movie: MovieDetail, progress: WatchMediaProgress?, sourceRoute: MediaRouteArgs): PlaybackRouteContract? {
        if (progress == null || progress.mediaId != movie.id || !progress.hasResumePosition) return null
        return movie.playbackTargetId?.let { target ->
            playbackRoute(target, movie.id, BrowseMediaType.Movie, sourceRoute, movie.libraryId, progress.positionSeconds, false)
        }
    }

    fun movieStartOver(movie: MovieDetail, sourceRoute: MediaRouteArgs): PlaybackRouteContract? = movie.playbackTargetId?.let { target ->
        playbackRoute(target, movie.id, BrowseMediaType.Movie, sourceRoute, movie.libraryId, null, true)
    }

    private fun movieServerResume(movie: MovieDetail, sourceRoute: MediaRouteArgs): PlaybackRouteContract? = movie.playbackTargetId?.let { target ->
        playbackRoute(target, movie.id, BrowseMediaType.Movie, sourceRoute, movie.libraryId, null, false)
    }

    fun episodeResume(episode: EpisodeDetail, progress: WatchMediaProgress?, sourceRoute: MediaRouteArgs): PlaybackRouteContract? {
        if (progress == null || progress.mediaId != episode.id || !progress.hasResumePosition) return null
        return episode.playbackTargetId?.let { target ->
            playbackRoute(target, episode.id, BrowseMediaType.Episode, sourceRoute, episode.libraryId, progress.positionSeconds, false)
        }
    }

    fun episodeStartOver(episode: EpisodeDetail, sourceRoute: MediaRouteArgs): PlaybackRouteContract? = episode.playbackTargetId?.let { target ->
        playbackRoute(target, episode.id, BrowseMediaType.Episode, sourceRoute, episode.libraryId, null, true)
    }

    fun seasonResumeRead(route: MediaRouteArgs, episodes: List<EpisodeDetail>, watchState: WatchRepositoryState): WatchParentResumeRead? =
        watchState.parentResume?.takeIf { it.demand == seasonResumeDemand(route, episodes) }

    /**
     * Season Play, chosen by the shared Rust rule over the completed parent read: the first
     * resumable episode resumes; with nothing resumable the next unwatched episode starts over
     * (D7), and with everything watched the first does.
     */
    fun seasonPlayback(route: MediaRouteArgs, episodes: List<EpisodeDetail>, watchState: WatchRepositoryState): PlaybackRouteContract? {
        val (chosen, chosenProgress) = seasonChoice(route, episodes, watchState) ?: return null
        return if (chosenProgress?.hasResumePosition == true) episodeResume(chosen, chosenProgress, route)
        else episodeStartOver(chosen, route)
    }

    /** The episode season Play starts and its progress, by the shared rule over the completed parent read. */
    fun seasonChoice(route: MediaRouteArgs, episodes: List<EpisodeDetail>, watchState: WatchRepositoryState): Pair<EpisodeDetail, WatchMediaProgress?>? {
        val read = seasonResumeRead(route, episodes, watchState)?.takeIf { it.complete } ?: return null
        val playable = episodes.filter { it.playbackTargetId != null }
        fun progress(episode: EpisodeDetail) =
            read.resume?.takeIf { it.mediaId == episode.id } ?: watchState.mediaProgress(episode.id)?.takeIf { it.mediaId == episode.id }
        val rows = playable.mapIndexed { index, episode ->
            EpisodeRow(episode.seasonNumber.toUInt(), episode.episodeNumber.toUInt(), episodeRowKey(index), progress(episode)?.episodeWatch ?: PlayIntentPolicy.unreadWatch)
        }
        val chosen = episodeRowIndex(nextEpisodeOf(rows, null))?.let(playable::getOrNull)
            ?: playable.firstOrNull { it.seasonNumber == 0 } ?: return null
        return chosen to progress(chosen)
    }

    fun episodeServerResume(episode: EpisodeDetail, sourceRoute: MediaRouteArgs): PlaybackRouteContract? = episode.playbackTargetId?.let { target ->
        playbackRoute(target, episode.id, BrowseMediaType.Episode, sourceRoute, episode.libraryId, null, false)
    }

    /**
     * Series Play: the server's next-up (its playable identity, else its episode key) wins, else
     * the shared Rust rule picks over the series' episodes in canonical order with the server's
     * per-episode states, which already follow the resume thresholds (D7, D9).
     */
    fun seriesNext(
        series: SeriesBundleDetail,
        nextEpisode: WatchNextEpisode?,
        sourceRoute: MediaRouteArgs,
        status: WatchSeriesStatus? = null,
    ): PlaybackRouteContract? {
        val server = nextEpisode?.takeUnless { it.key?.seasonNumber == 0 }?.playableMediaId?.let { playable ->
            series.episodes.firstOrNull { it.id == playable || it.fileId == playable }
        } ?: nextEpisode?.key?.let { key ->
            series.episodes.firstOrNull {
                it.seasonNumber == key.seasonNumber && it.episodeNumber == key.episodeNumber
            }
        }
        // Rows are keyed by position in `series.episodes`. The server's pick needs no local
        // rows; only the fallback reads them.
        val rows = series.episodes.mapIndexedNotNull { index, episode ->
            episode.takeIf { it.playbackTargetId != null }?.let {
                EpisodeRow(it.seasonNumber.toUInt(), it.episodeNumber.toUInt(), episodeRowKey(index), when (status?.episodeStatus(it.seasonNumber, it.episodeNumber)?.state) {
                    WatchEpisodeState.InProgress -> EpisodeWatch.IN_PROGRESS
                    WatchEpisodeState.Completed -> EpisodeWatch.COMPLETED
                    WatchEpisodeState.Unwatched, null -> EpisodeWatch.UNWATCHED
                })
            }
        }
        val serverKey = server?.takeIf { it.seasonNumber != 0 }?.let { series.episodes.indexOf(it) }?.let(::episodeRowKey)
        val episode = episodeRowIndex(nextEpisodeOf(rows, serverKey))?.let(series.episodes::getOrNull)
        val shouldResumeServerProgress = server?.seasonNumber != 0 && server != null && nextEpisode?.reason.equals("resume_in_progress", ignoreCase = true)
        return if (shouldResumeServerProgress) {
            episode?.let { episodeServerResume(it, sourceRoute) }
        } else {
            episode?.let { episodeStartOver(it, sourceRoute) }
        }
    }

    fun seriesStartOver(series: SeriesBundleDetail, sourceRoute: MediaRouteArgs): PlaybackRouteContract? =
        series.firstPlayableEpisode?.let { episodeStartOver(it, sourceRoute) }
}

object DetailCache {
    /** Normalize season links before opening a stack frame. */
    fun seriesAtSeason(state: LibraryRepositoryState, route: MediaRouteArgs): MediaRouteArgs {
        if (route.mediaType != BrowseMediaType.Season) return route
        matchingSeriesLibraries(state, route.libraryId).forEach { cached ->
            val season = cached.accessor.seasonById(route.mediaId) ?: return@forEach
            return route.copy(mediaType = BrowseMediaType.Series, mediaId = season.seriesId.toUuidString(),
                seriesId = season.seriesId.toUuidString(), selectedSeasonId = season.id.toUuidString())
        }
        return route
    }

    /** Resolve ownership without hydrating descriptions, credits or episode lists.
     * Home needs this identity for admission, not a full detail-page model. */
    fun libraryId(state: LibraryRepositoryState, route: MediaRouteArgs): String? = when (route.mediaType) {
        BrowseMediaType.Movie -> matchingMovieLibraries(state, route.libraryId).firstNotNullOfOrNull {
            it.accessor.movieById(route.mediaId)?.libraryId?.toUuidString()
        }
        BrowseMediaType.Series -> matchingSeriesLibraries(state, route.libraryId).firstNotNullOfOrNull {
            it.accessor.seriesById(route.mediaId)?.libraryId?.toUuidString()
        }
        BrowseMediaType.Episode -> matchingSeriesLibraries(state, route.libraryId).firstNotNullOfOrNull {
            it.accessor.episodeById(route.mediaId)?.libraryId?.toUuidString()
        }
        BrowseMediaType.Season -> matchingSeriesLibraries(state, route.libraryId).firstNotNullOfOrNull { cached ->
            cached.accessor.seasonById(route.mediaId)
                ?.let { cached.accessor.seriesById(it.seriesId.toUuidString())?.libraryId?.toUuidString() }
        }
        BrowseMediaType.Unknown -> null
    }

    fun resolve(state: LibraryRepositoryState?, route: MediaRouteArgs): DetailLoadResult {
        if (state == null) return missing(route, "Library cache has not loaded yet.")
        return when (route.mediaType) {
            BrowseMediaType.Movie -> resolveMovie(state, route)
            BrowseMediaType.Series -> resolveSeries(state, route)
            BrowseMediaType.Season -> resolveSeason(state, route)
            BrowseMediaType.Episode -> resolveEpisode(state, route)
            BrowseMediaType.Unknown -> missing(route, "This media type is not supported by the detail cache.")
        }
    }

    fun recoveryActions(route: MediaRouteArgs): DetailRecoveryActionVisibility = DetailRecoveryActionVisibility(
        clearSelectedCache = route.libraryId != null,
    )

    fun imageKeys(result: DetailLoadResult?, watchState: WatchRepositoryState = WatchRepositoryState()): Set<ImageRequestKey> =
        DetailPageMapper.imageKeys(result, watchState = watchState)

    private fun resolveMovie(state: LibraryRepositoryState, route: MediaRouteArgs): DetailLoadResult {
        matchingMovieLibraries(state, route.libraryId).forEach { cached ->
            val movie = cached.accessor.movieById(route.mediaId) ?: return@forEach
            return DetailLoadResult.Movie(route, movie.toDetail(cached.library.name))
        }
        return missing(route, "Movie not found in the selected repository cache. Retry cache sync or recover the connection.")
    }

    // The accessor is an immutable snapshot, so its converted series details and season episode
    // lists are memoized on it. Only those pure conversions are shared: each call still builds its
    // own DetailLoadResult with the caller's exact route, and a miss (Missing) is never cached.
    private data class SeriesBundleDetailKey(val seriesId: String)
    private data class SeasonEpisodesKey(val seriesId: String, val seasonNumber: Int, val libraryId: String)
    private class SeasonEpisodes(val siblings: List<EpisodeDetail>, val earlierFiles: List<String>)

    private fun resolveSeries(state: LibraryRepositoryState, route: MediaRouteArgs): DetailLoadResult {
        matchingSeriesLibraries(state, route.libraryId).forEach { cached ->
            val series = cached.accessor.seriesById(route.mediaId) ?: return@forEach
            val detail = cached.accessor.memoized(SeriesBundleDetailKey(route.mediaId)) {
                cached.accessor.bundleForSeries(route.mediaId).toDetail(series)
            }
            return DetailLoadResult.Series(route, detail)
        }
        return missing(route, "Series not found in the selected repository cache. Retry cache sync or recover the connection.")
    }

    private fun resolveSeason(state: LibraryRepositoryState, route: MediaRouteArgs): DetailLoadResult {
        matchingSeriesLibraries(state, route.libraryId).forEach { cached ->
            val season = cached.accessor.seasonById(route.mediaId) ?: return@forEach
            val parentSeriesId = season.seriesId.toUuidString()
            val parent = cached.accessor.seriesById(parentSeriesId)?.toDetail()
            val episodes = seasonEpisodes(cached.accessor, parentSeriesId, season.seasonNumber.toInt(),
                cached.library.id).siblings
            return DetailLoadResult.Season(route, parent, season.toDetail(), episodes)
        }
        return missing(route, "Season not found in cached series bundles. Retry episodes or recover the connection.")
    }

    private fun resolveEpisode(state: LibraryRepositoryState, route: MediaRouteArgs): DetailLoadResult {
        matchingSeriesLibraries(state, route.libraryId).forEach { cached ->
            val episode = cached.accessor.episodeById(route.mediaId) ?: return@forEach
            val parentSeriesId = episode.seriesId.toUuidString()
            val parent = cached.accessor.seriesById(parentSeriesId)?.toDetail()
            val detail = episode.toDetail()
            val season = seasonEpisodes(cached.accessor, parentSeriesId, detail.seasonNumber, cached.library.id)
            return DetailLoadResult.Episode(route, detail, parent, season.siblings,
                earlierSeasonAvailable = season.earlierFiles.any { it != detail.fileId })
        }
        return missing(route, "Episode not found in cached series bundles. Retry episodes or recover the connection.")
    }

    private fun seasonEpisodes(accessor: SeriesLibraryAccessor, seriesId: String, seasonNumber: Int,
        libraryId: String): SeasonEpisodes = accessor.memoized(SeasonEpisodesKey(seriesId, seasonNumber, libraryId)) {
        val episodes = accessor.episodesForSeries(seriesId)
        val siblings = episodes.filter { it.seasonNumber.toInt() == seasonNumber }
            .map(EpisodeReference::toDetail)
            .sortedWith(compareBy<EpisodeDetail> { it.seasonNumber }.thenBy { it.episodeNumber })
        // Two distinct files suffice to exclude the current file, even
        // for an episode spanning multiple entries. No extra bundle read.
        val earlier = if (seasonNumber <= 1) emptyList() else episodes.asSequence().filter {
            it.seasonNumber.toInt() in 1 until seasonNumber && it.episodeNumber.toInt() > 0 &&
                it.libraryId.toUuidString() == libraryId
        }.mapNotNull { it.file?.safeId() }.distinct().take(2).toList()
        SeasonEpisodes(siblings, earlier)
    }

    private fun missing(route: MediaRouteArgs, message: String): DetailLoadResult.Missing = DetailLoadResult.Missing(
        route = route,
        title = "Details unavailable",
        message = message,
        selectedLibraryId = route.libraryId,
    )

    private fun matchingMovieLibraries(state: LibraryRepositoryState, libraryId: String?): List<CachedMovieLibrary> =
        state.movieLibraries.filter { libraryId == null || it.library.id == libraryId }
            .ifEmpty { state.movieLibraries }

    private fun matchingSeriesLibraries(state: LibraryRepositoryState, libraryId: String?): List<CachedSeriesLibrary> =
        state.seriesLibraries.filter { libraryId == null || it.library.id == libraryId }
            .ifEmpty { state.seriesLibraries }
}

private fun SeriesBundleAccessor?.toDetail(series: SeriesReference): SeriesBundleDetail {
    val seriesDetail = series.toDetail()
    val seasonDetails = this?.seasons.orEmpty()
        .map(SeasonReference::toDetail)
        .sortedBy { com.ferrex.presentation.ffi.seasonOrder(it.seasonNumber.toUInt()) }
    val episodes = this?.episodes.orEmpty()
        .map(EpisodeReference::toDetail)
        .sortedWith(compareBy<EpisodeDetail> { it.seasonNumber }.thenBy { it.episodeNumber })
    val availability = if (episodes.isEmpty()) {
        EpisodesAvailability.Unavailable(
            message = "Episodes unavailable for this series bundle. Retry episodes to refresh the current per-series cache root.",
        )
    } else {
        EpisodesAvailability.Available(episodes.size)
    }
    return SeriesBundleDetail(
        series = seriesDetail,
        seasons = seasonDetails,
        episodesBySeason = episodes.groupBy { it.seasonNumber }.toSortedMap(),
        episodesAvailability = availability,
    )
}

private fun MovieReference.toDetail(@Suppress("UNUSED_PARAMETER") libraryName: String? = null): MovieDetail {
    val details = details
    return MovieDetail(
        id = id.toUuidString(),
        libraryId = libraryId.toUuidString(),
        title = title,
        overview = details?.overview.cleanOrNull(),
        releaseDate = details?.releaseDate.cleanOrNull(),
        runtimeMinutes = details?.runtime?.toInt()?.takeIf { it > 0 },
        voteAverage = details?.voteAverage?.takeIf { it > 0f },
        voteCount = details?.voteCount?.toInt()?.takeIf { it > 0 },
        contentRating = details?.contentRating.cleanOrNull(),
        genres = details?.genreNames().orEmpty(),
        tagline = details?.tagline.cleanOrNull(),
        status = details?.status.cleanOrNull(),
        tmdbId = tmdbId.toLong().takeIf { it > 0L },
        fileId = file?.safeId(),
        fileName = file?.filename,
        images = details.movieImages(),
        cast = details?.castCredits().orEmpty(),
        crew = details?.crewCredits().orEmpty(),
        recommendations = details?.recommendationRefs().orEmpty(),
        similar = details?.similarRefs().orEmpty(),
    )
}

private fun SeriesReference.toDetail(): SeriesDetail {
    val details = details
    return SeriesDetail(
        id = id.toUuidString(),
        libraryId = libraryId.toUuidString(),
        title = title,
        overview = details?.overview.cleanOrNull(),
        firstAirDate = details?.firstAirDate.cleanOrNull(),
        lastAirDate = details?.lastAirDate.cleanOrNull(),
        availableSeasons = details?.availableSeasons?.toInt()?.takeIf { it > 0 },
        availableEpisodes = details?.availableEpisodes?.toInt()?.takeIf { it > 0 },
        numberOfSeasons = details?.numberOfSeasons?.toInt()?.takeIf { it > 0 },
        numberOfEpisodes = details?.numberOfEpisodes?.toInt()?.takeIf { it > 0 },
        voteAverage = details?.voteAverage?.takeIf { it > 0f },
        voteCount = details?.voteCount?.toInt()?.takeIf { it > 0 },
        contentRating = details?.contentRating.cleanOrNull(),
        genres = details?.genreNames().orEmpty(),
        tagline = details?.tagline.cleanOrNull(),
        status = details?.status.cleanOrNull(),
        inProduction = details?.inProduction ?: false,
        tmdbId = tmdbId.toLong().takeIf { it > 0L },
        images = details.seriesImages(),
        cast = details?.castCredits().orEmpty(),
        crew = details?.crewCredits().orEmpty(),
        recommendations = details?.recommendationRefs().orEmpty(),
        similar = details?.similarRefs().orEmpty(),
    )
}

private fun SeasonReference.toDetail(): SeasonDetail {
    val details = details
    val fallbackTitle = "Season ${seasonNumber.toInt()}"
    return SeasonDetail(
        id = id.toUuidString(),
        seasonNumber = seasonNumber.toInt(),
        title = details?.name.cleanOrNull() ?: fallbackTitle,
        overview = details?.overview.cleanOrNull(),
        airDate = details?.airDate.cleanOrNull(),
        episodeCount = details?.episodeCount?.toInt()?.takeIf { it > 0 },
        runtimeMinutes = details?.runtime?.toInt()?.takeIf { it > 0 },
        images = details.seasonImages(),
    )
}

private fun EpisodeReference.toDetail(): EpisodeDetail {
    val details = details
    val season = seasonNumber.toInt()
    val episode = episodeNumber.toInt()
    val fallbackTitle = "S${season} E${episode}"
    return EpisodeDetail(
        id = id.toUuidString(),
        seasonId = seasonId.toUuidString(),
        libraryId = libraryId.toUuidString(),
        seriesId = seriesId.toUuidString(),
        seasonNumber = season,
        episodeNumber = episode,
        title = details?.name.cleanOrNull() ?: fallbackTitle,
        overview = details?.overview.cleanOrNull(),
        airDate = details?.airDate.cleanOrNull(),
        runtimeMinutes = details?.runtime?.toInt()?.takeIf { it > 0 },
        tmdbSeriesId = tmdbSeriesId.toLong().takeIf { it > 0L },
        fileId = file?.safeId(),
        fileName = file?.filename,
        images = details.episodeImages(),
        guestStars = details?.guestStarCredits().orEmpty(),
        crew = details?.crewCredits().orEmpty(),
    )
}

private fun MediaFile.safeId(): String? = runCatching { id.toUuidString() }.getOrNull()

private fun EnhancedMovieDetails?.movieImages(): DetailImageSet = DetailImageSet(
    poster = this?.primaryPosterIid?.toUuidString()?.let { ImageRequestKey(it, BrowseImageCategory.Poster) },
    backdrop = this?.primaryBackdropIid?.toUuidString()?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop) },
    posterFallbackPath = this?.posterPath.cleanOrNull(),
    backdropFallbackPath = this?.backdropPath.cleanOrNull(),
)

private fun EnhancedSeriesDetails?.seriesImages(): DetailImageSet = DetailImageSet(
    poster = this?.primaryPosterIid?.toUuidString()?.let { ImageRequestKey(it, BrowseImageCategory.Poster) },
    backdrop = this?.primaryBackdropIid?.toUuidString()?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop) },
    posterFallbackPath = this?.posterPath.cleanOrNull(),
    backdropFallbackPath = this?.backdropPath.cleanOrNull(),
)

private fun SeasonDetails?.seasonImages(): DetailImageSet = DetailImageSet(
    poster = this?.primaryPosterIid?.toUuidString()?.let { ImageRequestKey(it, BrowseImageCategory.Poster) },
    posterFallbackPath = this?.posterPath.cleanOrNull(),
)

private fun EpisodeDetails?.episodeImages(): DetailImageSet = DetailImageSet(
    still = this?.primaryStillIid?.toUuidString()?.let { ImageRequestKey(it, BrowseImageCategory.Episode) },
    stillFallbackPath = this?.stillPath.cleanOrNull(),
)

private fun FlatCreditProfile?.profileImages(): DetailProfileImageSet = DetailProfileImageSet(
    profile = this?.profileIid?.toUuidString()?.let { ImageRequestKey(it, BrowseImageCategory.Profile) },
    profileFallbackPath = this?.profilePath.cleanOrNull(),
)

private fun FlatCastCredit.toDetailCastCredit(): DetailCastCredit {
    val profile = profile
    return DetailCastCredit(
        personTmdbId = id.toPositiveLongOrNull(),
        personId = profile?.personId?.toUuidString(),
        creditId = creditId.cleanOrNull(),
        castId = castId.toPositiveLongOrNull(),
        name = name.cleanOrNull() ?: "Unknown cast member",
        originalName = originalName.cleanOrNull(),
        character = character.cleanOrNull(),
        order = order.toClampedInt(),
        gender = gender.toInt().takeIf { it > 0 },
        knownForDepartment = knownForDepartment.cleanOrNull(),
        profileImages = profile.profileImages(),
    )
}

private fun FlatCrewCredit.toDetailCrewCredit(): DetailCrewCredit {
    val profile = profile
    return DetailCrewCredit(
        personTmdbId = id.toPositiveLongOrNull(),
        personId = profile?.personId?.toUuidString(),
        creditId = creditId.cleanOrNull(),
        name = name.cleanOrNull() ?: "Unknown crew member",
        job = job.cleanOrNull() ?: "Crew",
        department = department.cleanOrNull() ?: "Crew",
        gender = gender.toInt().takeIf { it > 0 },
        knownForDepartment = knownForDepartment.cleanOrNull(),
        originalName = originalName.cleanOrNull(),
        profileImages = profile.profileImages(),
    )
}

private fun FlatRelatedMediaRef.toDetailRelatedMediaRef(): DetailRelatedMediaRef = DetailRelatedMediaRef(
    tmdbId = tmdbId.toPositiveLongOrNull(),
    title = title.cleanOrNull(),
)

private fun EnhancedMovieDetails.castCredits(): List<DetailCastCredit> = buildList {
    for (index in 0 until castLength) {
        cast(index)?.toDetailCastCredit()?.let(::add)
    }
}

private fun EnhancedMovieDetails.crewCredits(): List<DetailCrewCredit> = buildList {
    for (index in 0 until crewLength) {
        crew(index)?.toDetailCrewCredit()?.let(::add)
    }
}

private fun EnhancedMovieDetails.recommendationRefs(): List<DetailRelatedMediaRef> = buildList {
    for (index in 0 until recommendationsLength) {
        recommendations(index)?.toDetailRelatedMediaRef()?.let(::add)
    }
}

private fun EnhancedMovieDetails.similarRefs(): List<DetailRelatedMediaRef> = buildList {
    for (index in 0 until similarLength) {
        similar(index)?.toDetailRelatedMediaRef()?.let(::add)
    }
}

private fun EnhancedSeriesDetails.castCredits(): List<DetailCastCredit> = buildList {
    for (index in 0 until castLength) {
        cast(index)?.toDetailCastCredit()?.let(::add)
    }
}

private fun EnhancedSeriesDetails.crewCredits(): List<DetailCrewCredit> = buildList {
    for (index in 0 until crewLength) {
        crew(index)?.toDetailCrewCredit()?.let(::add)
    }
}

private fun EnhancedSeriesDetails.recommendationRefs(): List<DetailRelatedMediaRef> = buildList {
    for (index in 0 until recommendationsLength) {
        recommendations(index)?.toDetailRelatedMediaRef()?.let(::add)
    }
}

private fun EnhancedSeriesDetails.similarRefs(): List<DetailRelatedMediaRef> = buildList {
    for (index in 0 until similarLength) {
        similar(index)?.toDetailRelatedMediaRef()?.let(::add)
    }
}

private fun EpisodeDetails.guestStarCredits(): List<DetailCastCredit> = buildList {
    for (index in 0 until guestStarsLength) {
        guestStars(index)?.toDetailCastCredit()?.let(::add)
    }
}

private fun EpisodeDetails.crewCredits(): List<DetailCrewCredit> = buildList {
    for (index in 0 until crewLength) {
        crew(index)?.toDetailCrewCredit()?.let(::add)
    }
}

private fun ULong.toPositiveLongOrNull(): Long? = takeIf { value ->
    value > 0UL && value <= Long.MAX_VALUE.toULong()
}?.toLong()

private fun UInt.toClampedInt(): Int = coerceAtMost(Int.MAX_VALUE.toUInt()).toInt()

private fun EnhancedMovieDetails.genreNames(): List<String> = buildList {
    for (index in 0 until genresLength) {
        genres(index)?.name?.cleanOrNull()?.let(::add)
    }
}

private fun EnhancedSeriesDetails.genreNames(): List<String> = buildList {
    for (index in 0 until genresLength) {
        genres(index)?.name?.cleanOrNull()?.let(::add)
    }
}

private fun String?.cleanOrNull(): String? = this?.trim()?.takeIf { it.isNotEmpty() }

/** Preserve the captured caller surface when a targeted resolver returns canonical owned details. */
internal fun DetailLoadResult.withSourceSurface(source: com.ferrex.android.core.browse.BrowseSourceSurface): DetailLoadResult = when (this) {
    is DetailLoadResult.Movie -> copy(route = route.copy(sourceSurface = source))
    is DetailLoadResult.Series -> copy(route = route.copy(sourceSurface = source))
    is DetailLoadResult.Season -> copy(route = route.copy(sourceSurface = source))
    is DetailLoadResult.Episode -> copy(route = route.copy(sourceSurface = source))
    is DetailLoadResult.Missing -> copy(route = route.copy(sourceSurface = source))
}

/**
 * This loaded result shown on [target], or null when it is Missing or names other media.
 *
 * A targeted resolve answers with the media's bare canonical route, while a frame reached inside a
 * series also carries its season and episode selection and navigation flags. The same media in the
 * same owning library is the same page, so the result is rebound to [target]: the page then reads
 * the frame's own selection, and route checks against the frame keep holding.
 */
internal fun DetailLoadResult.hydrationFor(target: MediaRouteArgs): DetailLoadResult? {
    // Navigation frames carry lowercased ids (AndroidNavigation.itemKey); the media is the same.
    if (route.mediaType != target.mediaType || !route.mediaId.equals(target.mediaId, ignoreCase = true) ||
        route.libraryId == null || !route.libraryId.equals(target.libraryId, ignoreCase = true)) return null
    return when (this) {
        is DetailLoadResult.Movie -> copy(route = target)
        is DetailLoadResult.Series -> copy(route = target)
        is DetailLoadResult.Season -> copy(route = target)
        is DetailLoadResult.Episode -> copy(route = target)
        is DetailLoadResult.Missing -> null
    }
}
