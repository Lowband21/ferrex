package com.ferrex.android.core.detail

import com.ferrex.android.core.playback.ordinaryPlaybackTarget
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
import com.ferrex.android.core.library.LibraryFlatBuffers
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.MovieLibraryAccessor
import com.ferrex.android.core.library.SeriesLibraryAccessor
import com.ferrex.android.core.library.toFlatBufferUuid
import com.ferrex.android.core.watch.WatchEpisodeKey
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchNextEpisode
import com.ferrex.android.core.watch.WatchRepositoryState
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.details.CastCredit
import ferrex.details.CreditProfile
import ferrex.details.CrewCredit
import ferrex.details.EnhancedMovieDetails
import ferrex.details.EnhancedSeriesDetails
import ferrex.details.EpisodeDetails
import ferrex.details.RelatedMediaRef
import ferrex.details.SeasonDetails
import ferrex.files.MediaFile
import ferrex.library.MediaBatchData
import ferrex.library.SeriesBundleData
import ferrex.media.EpisodeReference
import ferrex.media.Media
import ferrex.media.MediaVariant
import ferrex.media.MovieReference
import ferrex.media.SeasonReference
import ferrex.media.SeriesReference
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@OptIn(ExperimentalUnsignedTypes::class)
class DetailCacheModelsTest {
    @Test
    fun movieDetailLoadsFromCachedBatchAndBuildsPlaybackContracts() {
        val ids = Ids()
        val library = LibraryInfo(ids.movieLibrary.toString(), "Movies", LibraryKind.Movies)
        val state = LibraryRepositoryState(
            movieLibraries = listOf(CachedMovieLibrary(library, MovieLibraryAccessor(moviePayload(ids)))),
        )
        val route = MediaRouteArgs(BrowseMediaType.Movie, ids.movie.toString(), library.id, BrowseSourceSurface.LibraryGrid)

        val result = DetailCache.resolve(state, route) as DetailLoadResult.Movie

        assertEquals("Cache Movie", result.detail.title)
        assertEquals("cached overview", result.detail.overview)
        assertEquals(ids.movieFile.toString(), result.detail.fileId)
        assertTrue(DetailCache.imageKeys(result).any { it.category == BrowseImageCategory.Poster })
        assertTrue(DetailCache.imageKeys(result).any { it.category == BrowseImageCategory.Backdrop })

        val resume = DetailRouteContracts.movieResume(
            movie = result.detail,
            progress = WatchMediaProgress(result.detail.id, positionSeconds = 120.0, durationSeconds = 1_200.0, percentage = 10.0),
            sourceRoute = route,
        )!!
        val startOver = DetailRouteContracts.movieStartOver(result.detail, route)!!

        assertEquals(ids.movieFile.toString(), resume.targetMediaId)
        assertEquals(ids.movie.toString(), resume.logicalMediaId)
        assertEquals(120.0, resume.startPositionSeconds!!, 0.0)
        assertFalse(resume.startOver)
        assertTrue(startOver.startOver)
    }

    @Test
    fun legacyDetailPayloadsWithoutRelationshipRailsParseSafely() {
        val ids = Ids()
        val movieLibrary = LibraryInfo(ids.movieLibrary.toString(), "Movies", LibraryKind.Movies)
        val seriesLibrary = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            movieLibraries = listOf(CachedMovieLibrary(movieLibrary, MovieLibraryAccessor(moviePayload(ids)))),
            seriesLibraries = listOf(CachedSeriesLibrary(seriesLibrary, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true)))),
        )

        val movie = DetailCache.resolve(
            state,
            MediaRouteArgs(BrowseMediaType.Movie, ids.movie.toString(), movieLibrary.id, BrowseSourceSurface.LibraryGrid),
        ) as DetailLoadResult.Movie
        val series = DetailCache.resolve(
            state,
            MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), seriesLibrary.id, BrowseSourceSurface.LibraryGrid),
        ) as DetailLoadResult.Series

        assertTrue(movie.detail.cast.isEmpty())
        assertTrue(movie.detail.crew.isEmpty())
        assertTrue(movie.detail.recommendations.isEmpty())
        assertTrue(movie.detail.similar.isEmpty())
        assertTrue(series.detail.series.cast.isEmpty())
        assertTrue(series.detail.series.crew.isEmpty())
        assertTrue(series.detail.series.recommendations.isEmpty())
        assertTrue(series.detail.series.similar.isEmpty())
        assertTrue(series.detail.episodes.single().guestStars.isEmpty())
        assertTrue(series.detail.episodes.single().crew.isEmpty())
        assertFalse(DetailCache.imageKeys(movie).any { it.category == BrowseImageCategory.Profile })
    }

    @Test
    fun detailCreditsProfilesAndRelatedRailsLoadFromCachedPayloads() {
        val ids = Ids()
        val movieLibrary = LibraryInfo(ids.movieLibrary.toString(), "Movies", LibraryKind.Movies)
        val seriesLibrary = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            movieLibraries = listOf(CachedMovieLibrary(movieLibrary, MovieLibraryAccessor(moviePayload(ids, includeCredits = true)))),
            seriesLibraries = listOf(
                CachedSeriesLibrary(
                    seriesLibrary,
                    SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true, includeCredits = true)),
                ),
            ),
        )

        val movie = DetailCache.resolve(
            state,
            MediaRouteArgs(BrowseMediaType.Movie, ids.movie.toString(), movieLibrary.id, BrowseSourceSurface.LibraryGrid),
        ) as DetailLoadResult.Movie
        val series = DetailCache.resolve(
            state,
            MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), seriesLibrary.id, BrowseSourceSurface.LibraryGrid),
        ) as DetailLoadResult.Series

        val actor = movie.detail.cast.single()
        assertEquals("Actor One", actor.name)
        assertEquals("Hero", actor.character)
        assertEquals(ids.actorPerson.toString(), actor.personId)
        assertEquals(ImageRequestKey(ids.actorProfile.toString(), BrowseImageCategory.Profile), actor.profileImages.profile)
        assertEquals("/profiles/actor.jpg", actor.profileImages.profileFallbackPath)
        assertEquals("Director", movie.detail.crew.single().job)
        assertEquals("Recommended Movie", movie.detail.recommendations.single().title)
        assertEquals(9001L, movie.detail.recommendations.single().tmdbId)
        assertEquals("Similar Movie", movie.detail.similar.single().title)
        assertTrue(DetailCache.imageKeys(movie).contains(ImageRequestKey(ids.actorProfile.toString(), BrowseImageCategory.Profile)))
        assertTrue(DetailCache.imageKeys(movie).contains(ImageRequestKey(ids.crewProfile.toString(), BrowseImageCategory.Profile)))

        assertEquals("Series Actor", series.detail.series.cast.single().name)
        assertEquals("Recommended Series", series.detail.series.recommendations.single().title)
        assertEquals("Similar Series", series.detail.series.similar.single().title)
        val episode = series.detail.episodes.single()
        assertEquals("Guest Star", episode.guestStars.single().name)
        assertEquals("Episode Writer", episode.crew.single().job)
        assertTrue(DetailCache.imageKeys(series).contains(ImageRequestKey(ids.guestProfile.toString(), BrowseImageCategory.Profile)))
        assertTrue(DetailCache.imageKeys(series).contains(ImageRequestKey(ids.crewProfile.toString(), BrowseImageCategory.Profile)))
    }

    @Test
    fun continuePlaybackUsesContinueSourceAndServerResumeFallback() {
        val ids = Ids()
        val library = LibraryInfo(ids.movieLibrary.toString(), "Movies", LibraryKind.Movies)
        val state = LibraryRepositoryState(
            movieLibraries = listOf(CachedMovieLibrary(library, MovieLibraryAccessor(moviePayload(ids)))),
        )
        val route = MediaRouteArgs(BrowseMediaType.Movie, ids.movie.toString(), null, BrowseSourceSurface.HomeContinueWatching)
        val result = DetailCache.resolve(state, route)

        val serverResume = DetailRouteContracts.continuePlayback(result, WatchRepositoryState())!!
        val localResume = DetailRouteContracts.continuePlayback(
            result,
            WatchRepositoryState(
                media = mapOf(
                    ids.movie.toString() to WatchMediaProgress(
                        mediaId = ids.movie.toString(),
                        positionSeconds = 45.0,
                        durationSeconds = 1_200.0,
                    ),
                ),
            ),
        )!!

        assertEquals(ids.movieFile.toString(), serverResume.targetMediaId)
        assertEquals(ids.movie.toString(), serverResume.logicalMediaId)
        assertFalse(serverResume.startOver)
        assertNull(serverResume.startPositionSeconds)
        assertEquals(route.copy(libraryId = library.id).toRouteString(), serverResume.sourceDetailRoute)
        assertEquals(45.0, localResume.startPositionSeconds!!, 0.0)
        assertFalse(localResume.startOver)
    }

    @Test
    fun coldDetailsCarryResolvedOwnerIntoPlaybackAcrossAllCallerTypes() {
        val ids = Ids()
        val movies = LibraryInfo(ids.movieLibrary.toString(), "Movies", LibraryKind.Movies)
        val shows = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            movieLibraries = listOf(CachedMovieLibrary(movies, MovieLibraryAccessor(moviePayload(ids)))),
            seriesLibraries = listOf(CachedSeriesLibrary(shows, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true)))),
        )
        val watch = WatchRepositoryState(media = mapOf(
            ids.episode.toString() to WatchMediaProgress(ids.episode.toString(), positionSeconds = 123.0, durationSeconds = 1_200.0),
        ))
        val routes = listOf(
            MediaRouteArgs(BrowseMediaType.Movie, ids.movie.toString(), null, BrowseSourceSurface.HomeContinueWatching),
            MediaRouteArgs(BrowseMediaType.Episode, ids.episode.toString(), null, BrowseSourceSurface.HomeContinueWatching),
            MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), null, BrowseSourceSurface.HomeShelf),
            MediaRouteArgs(BrowseMediaType.Season, ids.season.toString(), null, BrowseSourceSurface.LibraryGrid),
        )

        routes.forEach { caller ->
            val detail = DetailCache.resolve(state, caller)
            val actualWatch = if (detail is DetailLoadResult.Season) {
                val demand = seasonResumeDemand(detail.route, detail.episodes)
                watch.copy(parentResume = com.ferrex.android.core.watch.WatchParentResumeRead(demand,
                    com.ferrex.android.core.watch.WatchParentResumePhase.Ready, demand.episodes.map { it.mediaId }))
            } else watch
            // The page maps a cold navigation route, as TV does after resolving Details.
            val action = DetailPageMapper.toPage(detail, actualWatch).actions.first {
                it.enabled && it.kind in setOf(DetailPageActionKind.Resume, DetailPageActionKind.Play)
            }
            val contract = requireNotNull(action.playbackContract)
            val owner = if (caller.mediaType == BrowseMediaType.Movie) movies.id else shows.id
            assertEquals(caller.copy(libraryId = owner), MediaRoutePersistence.decodeRouteString(contract.sourceDetailRoute))
            val selected = requireNotNull(ordinaryPlaybackTarget(contract))
            val authoritative = DetailCache.resolve(state, selected)
            val actualFile = when (authoritative) {
                is DetailLoadResult.Movie -> authoritative.detail.playbackTargetId
                is DetailLoadResult.Episode -> authoritative.detail.playbackTargetId
                else -> null
            }
            assertEquals(actualFile, contract.targetMediaId)
            if (caller.mediaType == BrowseMediaType.Episode) {
                assertEquals(123.0, requireNotNull(contract.startPositionSeconds), 0.0)
                assertFalse(contract.startOver)
            }
        }
    }

    @Test
    fun detailsCannotReplaceAnExplicitDifferentLibraryOrForgeTheLogicalTarget() {
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(seriesLibraries = listOf(CachedSeriesLibrary(
            library, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true)))))
        val caller = MediaRouteArgs(BrowseMediaType.Episode, ids.episode.toString(), null, BrowseSourceSurface.HomeContinueWatching)
        val episode = (DetailCache.resolve(state, caller) as DetailLoadResult.Episode).detail
        assertNull(DetailRouteContracts.episodeStartOver(episode, caller.copy(libraryId = uuid(999).toString())))
        val accepted = requireNotNull(DetailRouteContracts.episodeStartOver(episode, caller))
        assertNull(ordinaryPlaybackTarget(accepted.copy(logicalMediaId = uuid(998).toString())))
    }

    @Test
    fun movieCacheMissProducesRecoverableActions() {
        val route = MediaRouteArgs(BrowseMediaType.Movie, uuid(999).toString(), uuid(1).toString(), BrowseSourceSurface.LibraryGrid)

        val result = DetailCache.resolve(LibraryRepositoryState(), route)
        val actions = DetailCache.recoveryActions(route)

        assertTrue(result is DetailLoadResult.Missing)
        assertTrue(actions.back)
        assertTrue(actions.retryCacheSync)
        assertTrue(actions.clearSelectedCache)
        assertTrue(actions.changeServer)
        assertTrue(actions.resetConnection)
    }

    @Test
    fun playbackContractsRequireMediaFileIdsAndKeepCacheRecoveryAvailable() {
        val ids = Ids()
        val movieLibrary = LibraryInfo(ids.movieLibrary.toString(), "Movies", LibraryKind.Movies)
        val seriesLibrary = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            movieLibraries = listOf(CachedMovieLibrary(movieLibrary, MovieLibraryAccessor(moviePayload(ids, includeFile = false)))),
            seriesLibraries = listOf(CachedSeriesLibrary(seriesLibrary, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true, includeEpisodeFile = false)))),
        )
        val movieRoute = MediaRouteArgs(BrowseMediaType.Movie, ids.movie.toString(), movieLibrary.id, BrowseSourceSurface.LibraryGrid)
        val seriesRoute = MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), seriesLibrary.id, BrowseSourceSurface.LibraryGrid)

        val movieResult = DetailCache.resolve(state, movieRoute) as DetailLoadResult.Movie
        val seriesResult = DetailCache.resolve(state, seriesRoute) as DetailLoadResult.Series
        val episode = seriesResult.detail.episodes.single()

        assertNull(movieResult.detail.fileId)
        assertNull(DetailRouteContracts.movieStartOver(movieResult.detail, movieRoute))
        assertNull(
            DetailRouteContracts.movieResume(
                movieResult.detail,
                WatchMediaProgress(movieResult.detail.id, positionSeconds = 10.0, durationSeconds = 100.0),
                movieRoute,
            ),
        )
        assertTrue(DetailCache.recoveryActions(movieRoute).retryCacheSync)
        assertTrue(DetailCache.recoveryActions(movieRoute).changeServer)

        assertNull(episode.fileId)
        assertNull(seriesResult.detail.firstPlayableEpisode)
        assertNull(DetailRouteContracts.episodeStartOver(episode, seriesRoute))
        assertNull(DetailRouteContracts.seriesStartOver(seriesResult.detail, seriesRoute))
        assertNull(
            DetailRouteContracts.seriesNext(
                series = seriesResult.detail,
                nextEpisode = WatchNextEpisode(
                    key = WatchEpisodeKey(tmdbSeriesId = 1234, seasonNumber = 1, episodeNumber = 1),
                    playableMediaId = ids.episode.toString(),
                    reason = "resume_in_progress",
                ),
                sourceRoute = seriesRoute,
            ),
        )
        assertTrue(DetailCache.recoveryActions(seriesRoute).retryCacheSync)
    }

    @Test
    fun seriesNextResumeReasonBuildsServerResumeContract() {
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            seriesLibraries = listOf(CachedSeriesLibrary(library, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true)))),
        )
        val route = MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), library.id, BrowseSourceSurface.LibraryGrid)
        val result = DetailCache.resolve(state, route) as DetailLoadResult.Series

        val contract = DetailRouteContracts.seriesNext(
            series = result.detail,
            nextEpisode = WatchNextEpisode(
                key = WatchEpisodeKey(tmdbSeriesId = 1234, seasonNumber = 1, episodeNumber = 1),
                playableMediaId = ids.episodeFile.toString(),
                reason = "resume_in_progress",
            ),
            sourceRoute = route,
        )!!

        assertEquals(ids.episodeFile.toString(), contract.targetMediaId)
        assertEquals(ids.episode.toString(), contract.logicalMediaId)
        assertFalse(contract.startOver)
        assertNull(contract.startPositionSeconds)
    }

    @Test
    fun unwatchedEpisodeFromSeriesAndSeasonResolvesItsOwnAuthorityTargetAndRetainsCaller() {
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(seriesLibraries = listOf(CachedSeriesLibrary(
            library, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true)))))
        for ((kind, id) in listOf(BrowseMediaType.Series to ids.series, BrowseMediaType.Season to ids.season)) {
            val caller = MediaRouteArgs(kind, id.toString(), library.id, BrowseSourceSurface.LibraryGrid)
            val detail = DetailCache.resolve(state, caller)
            val progress = if (detail is DetailLoadResult.Season) {
                assertNull(DetailRouteContracts.continuePlayback(detail, WatchRepositoryState()))
                val demand = seasonResumeDemand(detail.route, detail.episodes)
                WatchRepositoryState(parentResume = com.ferrex.android.core.watch.WatchParentResumeRead(demand,
                    com.ferrex.android.core.watch.WatchParentResumePhase.Ready, demand.episodes.map { it.mediaId }))
            } else WatchRepositoryState()
            val contract = requireNotNull(DetailRouteContracts.continuePlayback(detail, progress))
            val selected = requireNotNull(ordinaryPlaybackTarget(contract))
            val episode = DetailCache.resolve(state, selected) as DetailLoadResult.Episode
            assertEquals(ids.episode.toString(), selected.mediaId)
            assertEquals(library.id, selected.libraryId)
            assertEquals(episode.detail.playbackTargetId, contract.targetMediaId)
            assertEquals(caller.toRouteString(), contract.sourceDetailRoute)
            assertTrue(contract.startOver)
            assertNull(ordinaryPlaybackTarget(contract.copy(sourceDetailRoute = caller.copy(libraryId = null).toRouteString())))
        }
    }

    @Test
    fun seriesDetailUsesCurrentPerSeriesBundleRootForSeasonsAndEpisodes() {
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            seriesLibraries = listOf(CachedSeriesLibrary(library, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true)))),
        )
        val route = MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), library.id, BrowseSourceSurface.LibraryGrid)

        val result = DetailCache.resolve(state, route) as DetailLoadResult.Series

        assertEquals("Cache Series", result.detail.series.title)
        assertEquals(listOf(1), result.detail.seasons.map { it.seasonNumber })
        assertEquals(1, result.detail.episodes.size)
        assertTrue(result.detail.episodesAvailability is EpisodesAvailability.Available)
        assertEquals(ids.episodeFile.toString(), result.detail.firstPlayableEpisode?.fileId)
        assertTrue(DetailCache.imageKeys(result).any { it.category == BrowseImageCategory.Episode })
    }

    @Test
    fun seasonDetailLoadsFromCachedSeriesBundleAsStandaloneSurface() {
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            seriesLibraries = listOf(CachedSeriesLibrary(library, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true)))),
        )
        val route = MediaRouteArgs(BrowseMediaType.Season, ids.season.toString(), library.id, BrowseSourceSurface.LibraryGrid)

        val result = DetailCache.resolve(state, route) as DetailLoadResult.Season
        val page = DetailPageMapper.toPage(result)

        assertEquals("Season 1", result.season.title)
        assertEquals("Cache Series", result.series?.title)
        assertEquals(listOf(ids.episode.toString()), result.episodes.map { it.id })
        assertEquals(DetailPageKind.Season, page.kind)
        assertEquals(DetailRailState.Available, page.rail(DetailRailKind.Episodes)?.state)
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.Play })
        assertTrue(DetailCache.imageKeys(result).any { it.category == BrowseImageCategory.Episode })
    }

    @Test
    fun seriesWithoutParsedEpisodesShowsRetryableUnavailableStateNotIndefiniteLoading() {
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val state = LibraryRepositoryState(
            seriesLibraries = listOf(CachedSeriesLibrary(library, SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = false)))),
        )
        val route = MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), library.id, BrowseSourceSurface.LibraryGrid)

        val result = DetailCache.resolve(state, route) as DetailLoadResult.Series
        val unavailable = result.detail.episodesAvailability as EpisodesAvailability.Unavailable

        assertTrue(unavailable.message.contains("Episodes unavailable"))
        assertFalse(unavailable.message.contains("loading", ignoreCase = true))
        assertEquals("Retry episodes", unavailable.retryLabel)
    }

    @Test
    fun recoveryActionsHideSelectedCacheClearWhenRouteHasNoLibrary() {
        val route = MediaRouteArgs(BrowseMediaType.Episode, uuid(77).toString(), null, BrowseSourceSurface.HomeContinueWatching)

        val actions = DetailCache.recoveryActions(route)

        assertTrue(actions.back)
        assertTrue(actions.retryCacheSync)
        assertFalse(actions.clearSelectedCache)
    }

    @Test
    fun resolveReusesConvertedSeriesDataPerAccessorButBuildsEachResultForItsRoute() {
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        fun state() = LibraryRepositoryState(seriesLibraries = listOf(CachedSeriesLibrary(library,
            SeriesLibraryAccessor(seriesPayload(ids, includeEpisode = true, includeCredits = true)))))
        val current = state()
        val seriesRoute = MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), library.id, BrowseSourceSurface.LibraryGrid)
        val seasonRoute = MediaRouteArgs(BrowseMediaType.Season, ids.season.toString(), library.id, BrowseSourceSurface.LibraryGrid)
        val episodeRoute = MediaRouteArgs(BrowseMediaType.Episode, ids.episode.toString(), library.id, BrowseSourceSurface.LibraryGrid)

        val series = DetailCache.resolve(current, seriesRoute) as DetailLoadResult.Series
        val fromHome = DetailCache.resolve(current, seriesRoute.copy(sourceSurface = BrowseSourceSurface.HomeContinueWatching)) as DetailLoadResult.Series
        assertSame(series.detail, fromHome.detail)
        assertEquals(BrowseSourceSurface.HomeContinueWatching, fromHome.route.sourceSurface)
        assertEquals(seriesRoute, series.route)

        val season = DetailCache.resolve(current, seasonRoute) as DetailLoadResult.Season
        val seasonAgain = DetailCache.resolve(current, seasonRoute.copy(libraryId = null)) as DetailLoadResult.Season
        val episode = DetailCache.resolve(current, episodeRoute) as DetailLoadResult.Episode
        assertSame(season.episodes, seasonAgain.episodes)
        assertSame(season.episodes, episode.siblingEpisodes)
        assertNull(seasonAgain.route.libraryId)
        assertEquals(listOf(ids.episode.toString()), season.episodes.map { it.id })
        assertEquals(library.id, DetailCache.libraryId(current, seasonRoute))
        assertNull(DetailCache.libraryId(current, seasonRoute.copy(mediaId = uuid(404).toString())))
        assertTrue(DetailCache.resolve(current, seasonRoute.copy(mediaId = uuid(404).toString())) is DetailLoadResult.Missing)

        val replacement = state()
        val replacedSeries = DetailCache.resolve(replacement, seriesRoute) as DetailLoadResult.Series
        val replacedSeason = DetailCache.resolve(replacement, seasonRoute) as DetailLoadResult.Season
        assertNotSame(series.detail, replacedSeries.detail)
        assertEquals(series.detail, replacedSeries.detail)
        assertNotSame(season.episodes, replacedSeason.episodes)
        assertEquals(season.episodes, replacedSeason.episodes)
    }

    /**
     * Evidence only (`FERREX_DETAIL_BENCH=1`): a 200-episode series with 10 guest stars per episode.
     * "cold" is the first resolve on an accessor that was already built outside the timed region,
     * which is the unmemoized conversion cost (every resolve paid it before); "memoized" repeats on
     * one shared accessor.
     */
    @Test
    fun benchmarkLargeSeriesResolveAndPageProjections() {
        assumeTrue(System.getenv("FERREX_DETAIL_BENCH") == "1")
        val ids = Ids()
        val library = LibraryInfo(ids.seriesLibrary.toString(), "Series", LibraryKind.Series)
        val bundles = largeSeriesPayload(ids, episodes = 200, guestsPerEpisode = 10)
        fun state() = LibraryRepositoryState(seriesLibraries = listOf(CachedSeriesLibrary(library, SeriesLibraryAccessor(bundles))))
        val route = MediaRouteArgs(BrowseMediaType.Series, ids.series.toString(), library.id, BrowseSourceSurface.LibraryGrid)
        val shared = state()
        fun time(iterations: Int, block: () -> Unit): Long {
            repeat(iterations / 10 + 1) { block() }
            val started = System.nanoTime()
            repeat(iterations) { block() }
            return (System.nanoTime() - started) / iterations / 1_000
        }
        val result = DetailCache.resolve(shared, route) as DetailLoadResult.Series
        assertEquals(200, result.detail.episodes.size)
        val watch = WatchRepositoryState()
        repeat(20) { DetailCache.resolve(state(), route) }
        // Each accessor is built outside the timer and dropped after its one timed first resolve.
        var coldNanos = 0L
        repeat(200) {
            val cold = state()
            val started = System.nanoTime()
            DetailCache.resolve(cold, route)
            coldNanos += System.nanoTime() - started
        }
        val coldUs = coldNanos / 200 / 1_000
        val memoUs = time(1_000) { DetailCache.resolve(shared, route) }
        val pageUs = time(200) { DetailPageMapper.toPage(result, watch) }
        val keysUs = time(1_000) { DetailPageMapper.imageKeys(result) }
        val actionsUs = time(1_000) { DetailPageMapper.playbackActions(result, watch, true, null) }
        assertEquals(DetailPageMapper.toPage(result).imageKeys.toList(), DetailPageMapper.imageKeys(result).toList())
        println("FERREX_BENCH series_episodes=200 guests_per_episode=10 resolve_cold_us=$coldUs resolve_memoized_us=$memoUs " +
            "toPage_us=$pageUs imageKeys_us=$keysUs playbackActions_us=$actionsUs")
    }

    private fun largeSeriesPayload(ids: Ids, episodes: Int, guestsPerEpisode: Int): List<com.ferrex.android.core.library.ParsedSeriesBundle> {
        val builder = FlatBufferBuilder(1 shl 20)
        val media = buildList {
            add(seriesReference(builder, ids, includeCredits = true))
            add(seasonReference(builder, ids))
            for (number in 1..episodes) {
                val guests = EpisodeDetails.createGuestStarsVector(builder, IntArray(guestsPerEpisode) { guest ->
                    val seed = 10_000 + number * 100 + guest
                    castCredit(builder, uuid(seed), uuid(seed + 50), "Guest $number-$guest", "Role", "/profiles/$seed.jpg", seed.toULong())
                })
                val name = builder.createString("Episode $number")
                EpisodeDetails.startEpisodeDetails(builder)
                EpisodeDetails.addName(builder, name)
                EpisodeDetails.addSeasonNumber(builder, 1.toUShort())
                EpisodeDetails.addEpisodeNumber(builder, number.toUShort())
                EpisodeDetails.addPrimaryStillIid(builder, uuid(200_000 + number).toFlatBufferUuid(builder))
                EpisodeDetails.addGuestStars(builder, guests)
                val details = EpisodeDetails.endEpisodeDetails(builder)
                val file = mediaFile(builder, uuid(300_000 + number), "episode-$number.mkv")
                EpisodeReference.startEpisodeReference(builder)
                EpisodeReference.addSeasonNumber(builder, 1.toUShort())
                EpisodeReference.addEpisodeNumber(builder, number.toUShort())
                EpisodeReference.addTmdbSeriesId(builder, 1234UL)
                EpisodeReference.addDetails(builder, details)
                EpisodeReference.addFile(builder, file)
                EpisodeReference.addLibraryId(builder, ids.seriesLibrary.toFlatBufferUuid(builder))
                EpisodeReference.addSeasonId(builder, ids.season.toFlatBufferUuid(builder))
                EpisodeReference.addSeriesId(builder, ids.series.toFlatBufferUuid(builder))
                EpisodeReference.addId(builder, uuid(100_000 + number).toFlatBufferUuid(builder))
                add(Media.createMedia(builder, MediaVariant.EpisodeReference, EpisodeReference.endEpisodeReference(builder)))
            }
        }.toIntArray()
        val items = SeriesBundleData.createItemsVector(builder, media)
        SeriesBundleData.startSeriesBundleData(builder)
        SeriesBundleData.addVersion(builder, 7UL)
        SeriesBundleData.addItems(builder, items)
        SeriesBundleData.addSeriesId(builder, ids.series.toFlatBufferUuid(builder))
        builder.finish(SeriesBundleData.endSeriesBundleData(builder))
        return LibraryFlatBuffers.parseSeriesPayload(builder.sizedByteArray().wrap(), expectedSeriesId = ids.series.toString()).getOrThrow()
    }

    private inner class Ids {
        val movieLibrary: UUID = uuid(1)
        val seriesLibrary: UUID = uuid(2)
        val movie: UUID = uuid(10)
        val movieFile: UUID = uuid(11)
        val series: UUID = uuid(20)
        val season: UUID = uuid(21)
        val episode: UUID = uuid(22)
        val episodeFile: UUID = uuid(23)
        val poster: UUID = uuid(30)
        val backdrop: UUID = uuid(31)
        val still: UUID = uuid(32)
        val actorPerson: UUID = uuid(40)
        val actorProfile: UUID = uuid(41)
        val crewPerson: UUID = uuid(42)
        val crewProfile: UUID = uuid(43)
        val guestPerson: UUID = uuid(44)
        val guestProfile: UUID = uuid(45)
    }

    private fun moviePayload(
        ids: Ids,
        includeFile: Boolean = true,
        includeCredits: Boolean = false,
    ): List<com.ferrex.android.core.library.ParsedMovieBatch> {
        val builder = FlatBufferBuilder(2048)
        val details = movieDetails(builder, ids, includeCredits)
        val file = if (includeFile) mediaFile(builder, ids.movieFile, "movie.mkv") else null
        val title = builder.createString("Cache Movie")
        MovieReference.startMovieReference(builder)
        MovieReference.addBatchId(builder, 1u)
        MovieReference.addTmdbId(builder, 100UL)
        MovieReference.addTitle(builder, title)
        MovieReference.addDetails(builder, details)
        file?.let { MovieReference.addFile(builder, it) }
        MovieReference.addLibraryId(builder, ids.movieLibrary.toFlatBufferUuid(builder))
        MovieReference.addId(builder, ids.movie.toFlatBufferUuid(builder))
        val movie = MovieReference.endMovieReference(builder)
        val media = Media.createMedia(builder, MediaVariant.MovieReference, movie)
        val items = MediaBatchData.createItemsVector(builder, intArrayOf(media))
        val root = MediaBatchData.createMediaBatchData(builder, 1u, 1UL, items)
        builder.finish(root)
        return LibraryFlatBuffers.parseMoviePayload(builder.sizedByteArray().wrap(), expectedBatchId = 1).getOrThrow()
    }

    private fun seriesPayload(
        ids: Ids,
        includeEpisode: Boolean,
        includeEpisodeFile: Boolean = true,
        includeCredits: Boolean = false,
    ): List<com.ferrex.android.core.library.ParsedSeriesBundle> {
        val builder = FlatBufferBuilder(4096)
        val media = buildList {
            add(seriesReference(builder, ids, includeCredits))
            add(seasonReference(builder, ids))
            if (includeEpisode) add(episodeReference(builder, ids, includeFile = includeEpisodeFile, includeCredits = includeCredits))
        }.toIntArray()
        val items = SeriesBundleData.createItemsVector(builder, media)
        SeriesBundleData.startSeriesBundleData(builder)
        SeriesBundleData.addVersion(builder, 7UL)
        SeriesBundleData.addItems(builder, items)
        SeriesBundleData.addSeriesId(builder, ids.series.toFlatBufferUuid(builder))
        val root = SeriesBundleData.endSeriesBundleData(builder)
        builder.finish(root)
        return LibraryFlatBuffers.parseSeriesPayload(builder.sizedByteArray().wrap(), expectedSeriesId = ids.series.toString()).getOrThrow()
    }

    private fun movieDetails(builder: FlatBufferBuilder, ids: Ids, includeCredits: Boolean = false): Int {
        val title = builder.createString("Cache Movie")
        val overview = builder.createString("cached overview")
        val release = builder.createString("2024-01-02")
        val cast = if (includeCredits) {
            EnhancedMovieDetails.createCastVector(
                builder,
                intArrayOf(castCredit(builder, ids.actorPerson, ids.actorProfile, "Actor One", "Hero", "/profiles/actor.jpg", 7001UL)),
            )
        } else {
            null
        }
        val crew = if (includeCredits) {
            EnhancedMovieDetails.createCrewVector(
                builder,
                intArrayOf(crewCredit(builder, ids.crewPerson, ids.crewProfile, "Director One", "Director", "Directing", "/profiles/crew.jpg", 7002UL)),
            )
        } else {
            null
        }
        val recommendations = if (includeCredits) {
            EnhancedMovieDetails.createRecommendationsVector(builder, intArrayOf(relatedRef(builder, 9001UL, "Recommended Movie")))
        } else {
            null
        }
        val similar = if (includeCredits) {
            EnhancedMovieDetails.createSimilarVector(builder, intArrayOf(relatedRef(builder, 9002UL, "Similar Movie")))
        } else {
            null
        }
        EnhancedMovieDetails.startEnhancedMovieDetails(builder)
        EnhancedMovieDetails.addTitle(builder, title)
        EnhancedMovieDetails.addOverview(builder, overview)
        EnhancedMovieDetails.addReleaseDate(builder, release)
        EnhancedMovieDetails.addRuntime(builder, 95u)
        EnhancedMovieDetails.addVoteAverage(builder, 7.5f)
        EnhancedMovieDetails.addPrimaryPosterIid(builder, ids.poster.toFlatBufferUuid(builder))
        EnhancedMovieDetails.addPrimaryBackdropIid(builder, ids.backdrop.toFlatBufferUuid(builder))
        cast?.let { EnhancedMovieDetails.addCast(builder, it) }
        crew?.let { EnhancedMovieDetails.addCrew(builder, it) }
        recommendations?.let { EnhancedMovieDetails.addRecommendations(builder, it) }
        similar?.let { EnhancedMovieDetails.addSimilar(builder, it) }
        return EnhancedMovieDetails.endEnhancedMovieDetails(builder)
    }

    private fun seriesDetails(builder: FlatBufferBuilder, ids: Ids, includeCredits: Boolean = false): Int {
        val name = builder.createString("Cache Series")
        val overview = builder.createString("series overview")
        val cast = if (includeCredits) {
            EnhancedSeriesDetails.createCastVector(
                builder,
                intArrayOf(castCredit(builder, ids.actorPerson, ids.actorProfile, "Series Actor", "Lead", "/profiles/series-actor.jpg", 8001UL)),
            )
        } else {
            null
        }
        val crew = if (includeCredits) {
            EnhancedSeriesDetails.createCrewVector(
                builder,
                intArrayOf(crewCredit(builder, ids.crewPerson, ids.crewProfile, "Showrunner One", "Showrunner", "Production", "/profiles/showrunner.jpg", 8002UL)),
            )
        } else {
            null
        }
        val recommendations = if (includeCredits) {
            EnhancedSeriesDetails.createRecommendationsVector(builder, intArrayOf(relatedRef(builder, 9101UL, "Recommended Series")))
        } else {
            null
        }
        val similar = if (includeCredits) {
            EnhancedSeriesDetails.createSimilarVector(builder, intArrayOf(relatedRef(builder, 9102UL, "Similar Series")))
        } else {
            null
        }
        EnhancedSeriesDetails.startEnhancedSeriesDetails(builder)
        EnhancedSeriesDetails.addName(builder, name)
        EnhancedSeriesDetails.addOverview(builder, overview)
        EnhancedSeriesDetails.addAvailableSeasons(builder, 1.toUShort())
        EnhancedSeriesDetails.addAvailableEpisodes(builder, 1.toUShort())
        EnhancedSeriesDetails.addPrimaryPosterIid(builder, ids.poster.toFlatBufferUuid(builder))
        EnhancedSeriesDetails.addPrimaryBackdropIid(builder, ids.backdrop.toFlatBufferUuid(builder))
        cast?.let { EnhancedSeriesDetails.addCast(builder, it) }
        crew?.let { EnhancedSeriesDetails.addCrew(builder, it) }
        recommendations?.let { EnhancedSeriesDetails.addRecommendations(builder, it) }
        similar?.let { EnhancedSeriesDetails.addSimilar(builder, it) }
        return EnhancedSeriesDetails.endEnhancedSeriesDetails(builder)
    }

    private fun seasonDetails(builder: FlatBufferBuilder): Int {
        val name = builder.createString("Season 1")
        SeasonDetails.startSeasonDetails(builder)
        SeasonDetails.addName(builder, name)
        SeasonDetails.addSeasonNumber(builder, 1.toUShort())
        SeasonDetails.addEpisodeCount(builder, 1.toUShort())
        return SeasonDetails.endSeasonDetails(builder)
    }

    private fun episodeDetails(builder: FlatBufferBuilder, ids: Ids, includeCredits: Boolean = false): Int {
        val name = builder.createString("Pilot")
        val guestStars = if (includeCredits) {
            EpisodeDetails.createGuestStarsVector(
                builder,
                intArrayOf(castCredit(builder, ids.guestPerson, ids.guestProfile, "Guest Star", "Guest", "/profiles/guest.jpg", 9201UL)),
            )
        } else {
            null
        }
        val crew = if (includeCredits) {
            EpisodeDetails.createCrewVector(
                builder,
                intArrayOf(crewCredit(builder, ids.crewPerson, ids.crewProfile, "Episode Writer", "Episode Writer", "Writing", "/profiles/episode-writer.jpg", 9202UL)),
            )
        } else {
            null
        }
        EpisodeDetails.startEpisodeDetails(builder)
        EpisodeDetails.addName(builder, name)
        EpisodeDetails.addSeasonNumber(builder, 1.toUShort())
        EpisodeDetails.addEpisodeNumber(builder, 1.toUShort())
        EpisodeDetails.addRuntime(builder, 42u)
        EpisodeDetails.addPrimaryStillIid(builder, ids.still.toFlatBufferUuid(builder))
        guestStars?.let { EpisodeDetails.addGuestStars(builder, it) }
        crew?.let { EpisodeDetails.addCrew(builder, it) }
        return EpisodeDetails.endEpisodeDetails(builder)
    }

    private fun seriesReference(builder: FlatBufferBuilder, ids: Ids, includeCredits: Boolean = false): Int {
        val title = builder.createString("Cache Series")
        val details = seriesDetails(builder, ids, includeCredits)
        SeriesReference.startSeriesReference(builder)
        SeriesReference.addTmdbId(builder, 1234UL)
        SeriesReference.addTitle(builder, title)
        SeriesReference.addDetails(builder, details)
        SeriesReference.addLibraryId(builder, ids.seriesLibrary.toFlatBufferUuid(builder))
        SeriesReference.addId(builder, ids.series.toFlatBufferUuid(builder))
        val series = SeriesReference.endSeriesReference(builder)
        return Media.createMedia(builder, MediaVariant.SeriesReference, series)
    }

    private fun seasonReference(builder: FlatBufferBuilder, ids: Ids): Int {
        val details = seasonDetails(builder)
        SeasonReference.startSeasonReference(builder)
        SeasonReference.addSeasonNumber(builder, 1.toUShort())
        SeasonReference.addTmdbSeriesId(builder, 1234UL)
        SeasonReference.addDetails(builder, details)
        SeasonReference.addLibraryId(builder, ids.seriesLibrary.toFlatBufferUuid(builder))
        SeasonReference.addSeriesId(builder, ids.series.toFlatBufferUuid(builder))
        SeasonReference.addId(builder, ids.season.toFlatBufferUuid(builder))
        val season = SeasonReference.endSeasonReference(builder)
        return Media.createMedia(builder, MediaVariant.SeasonReference, season)
    }

    private fun episodeReference(
        builder: FlatBufferBuilder,
        ids: Ids,
        includeFile: Boolean = true,
        includeCredits: Boolean = false,
    ): Int {
        val details = episodeDetails(builder, ids, includeCredits)
        val file = if (includeFile) mediaFile(builder, ids.episodeFile, "episode.mkv") else null
        EpisodeReference.startEpisodeReference(builder)
        EpisodeReference.addSeasonNumber(builder, 1.toUShort())
        EpisodeReference.addEpisodeNumber(builder, 1.toUShort())
        EpisodeReference.addTmdbSeriesId(builder, 1234UL)
        EpisodeReference.addDetails(builder, details)
        file?.let { EpisodeReference.addFile(builder, it) }
        EpisodeReference.addLibraryId(builder, ids.seriesLibrary.toFlatBufferUuid(builder))
        EpisodeReference.addSeasonId(builder, ids.season.toFlatBufferUuid(builder))
        EpisodeReference.addSeriesId(builder, ids.series.toFlatBufferUuid(builder))
        EpisodeReference.addId(builder, ids.episode.toFlatBufferUuid(builder))
        val episode = EpisodeReference.endEpisodeReference(builder)
        return Media.createMedia(builder, MediaVariant.EpisodeReference, episode)
    }

    private fun creditProfile(
        builder: FlatBufferBuilder,
        personId: UUID,
        profileId: UUID,
        profilePathValue: String,
    ): Int {
        val profilePath = builder.createString(profilePathValue)
        CreditProfile.startCreditProfile(builder)
        CreditProfile.addProfilePath(builder, profilePath)
        CreditProfile.addProfileIid(builder, profileId.toFlatBufferUuid(builder))
        CreditProfile.addPersonId(builder, personId.toFlatBufferUuid(builder))
        return CreditProfile.endCreditProfile(builder)
    }

    private fun castCredit(
        builder: FlatBufferBuilder,
        personId: UUID,
        profileId: UUID,
        nameValue: String,
        characterValue: String,
        profilePathValue: String,
        tmdbId: ULong,
    ): Int {
        val profile = creditProfile(builder, personId, profileId, profilePathValue)
        val name = builder.createString(nameValue)
        val character = builder.createString(characterValue)
        val knownFor = builder.createString("Acting")
        CastCredit.startCastCredit(builder)
        CastCredit.addId(builder, tmdbId)
        CastCredit.addName(builder, name)
        CastCredit.addCharacter(builder, character)
        CastCredit.addProfile(builder, profile)
        CastCredit.addKnownForDepartment(builder, knownFor)
        return CastCredit.endCastCredit(builder)
    }

    private fun crewCredit(
        builder: FlatBufferBuilder,
        personId: UUID,
        profileId: UUID,
        nameValue: String,
        jobValue: String,
        departmentValue: String,
        profilePathValue: String,
        tmdbId: ULong,
    ): Int {
        val profile = creditProfile(builder, personId, profileId, profilePathValue)
        val name = builder.createString(nameValue)
        val job = builder.createString(jobValue)
        val department = builder.createString(departmentValue)
        val knownFor = builder.createString(departmentValue)
        CrewCredit.startCrewCredit(builder)
        CrewCredit.addId(builder, tmdbId)
        CrewCredit.addName(builder, name)
        CrewCredit.addJob(builder, job)
        CrewCredit.addDepartment(builder, department)
        CrewCredit.addProfile(builder, profile)
        CrewCredit.addKnownForDepartment(builder, knownFor)
        return CrewCredit.endCrewCredit(builder)
    }

    private fun relatedRef(builder: FlatBufferBuilder, tmdbId: ULong, titleValue: String): Int {
        val title = builder.createString(titleValue)
        RelatedMediaRef.startRelatedMediaRef(builder)
        RelatedMediaRef.addTmdbId(builder, tmdbId)
        RelatedMediaRef.addTitle(builder, title)
        return RelatedMediaRef.endRelatedMediaRef(builder)
    }

    private fun mediaFile(builder: FlatBufferBuilder, fileId: UUID, filenameValue: String): Int {
        val filename = builder.createString(filenameValue)
        MediaFile.startMediaFile(builder)
        MediaFile.addFilename(builder, filename)
        MediaFile.addId(builder, fileId.toFlatBufferUuid(builder))
        return MediaFile.endMediaFile(builder)
    }

    private fun uuid(seed: Int): UUID = UUID(0x1111000000000000L + seed, 0x8888000000000000UL.toLong() + seed)

    private fun ByteArray.wrap(): ByteBuffer = ByteBuffer.wrap(this).order(ByteOrder.LITTLE_ENDIAN)
}
