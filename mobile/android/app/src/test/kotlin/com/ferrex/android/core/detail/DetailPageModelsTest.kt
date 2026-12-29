package com.ferrex.android.core.detail

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.RetryClassification
import com.ferrex.android.core.watch.WatchEpisodeKey
import com.ferrex.android.core.watch.WatchEpisodeState
import com.ferrex.android.core.watch.WatchEpisodeStatus
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchNextEpisode
import com.ferrex.android.core.watch.WatchParentResumePhase
import com.ferrex.android.core.watch.WatchParentResumeRead
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchSeasonStatus
import com.ferrex.android.core.watch.WatchSeriesStatus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DetailPageModelsTest {
    @Test
    fun moviePageNormalizesHeroActionsRailsAndPrefetchKeys() {
        val movie = movieDetail(
            progressFile = "movie-file",
            cast = listOf(castCredit("actor-one", "Actor One", "Captain", profile = key("actor-profile", BrowseImageCategory.Profile))),
            crew = listOf(crewCredit("crew-one", "Director One", "Director", profile = key("crew-profile", BrowseImageCategory.Profile))),
            recommendations = listOf(DetailRelatedMediaRef(tmdbId = 9001, title = "Recommended Movie")),
            similar = listOf(DetailRelatedMediaRef(tmdbId = 9002, title = "Similar Movie")),
        )
        val route = route(BrowseMediaType.Movie, movie.id, movie.libraryId)
        val page = DetailPageMapper.toPage(
            DetailLoadResult.Movie(route, movie),
            watchState = WatchRepositoryState(
                media = mapOf(movie.id to WatchMediaProgress(movie.id, positionSeconds = 120.0, durationSeconds = 1_200.0)),
            ),
        )

        assertEquals(DetailPageKind.Movie, page.kind)
        assertEquals(key("backdrop", BrowseImageCategory.Backdrop), page.hero.background.requestKey)
        assertEquals(key("poster", BrowseImageCategory.Poster), page.hero.foreground?.requestKey)
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.Resume && it.playbackContract?.startPositionSeconds == 120.0 })
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.StartOver })
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.ClearProgress })
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.MarkWatched && it.targetWatched == true })
        assertEquals(DetailRailState.Available, page.rail(DetailRailKind.Cast)?.state)
        assertEquals(DetailRailState.Available, page.rail(DetailRailKind.Crew)?.state)
        // Raw provider names have no authorized local destination, even in expanded Details.
        assertEquals(listOf(DetailRailKind.Cast, DetailRailKind.Crew), page.rails.map { it.kind })
        assertTrue(page.imageKeys.contains(key("backdrop", BrowseImageCategory.Backdrop)))
        assertTrue(page.imageKeys.contains(key("poster", BrowseImageCategory.Poster)))
        assertTrue(page.imageKeys.contains(key("actor-profile", BrowseImageCategory.Profile)))
        assertTrue(page.imageKeys.contains(key("crew-profile", BrowseImageCategory.Profile)))
    }

    /**
     * The bridge carries discrete events only: a page remapped because artwork resolved reuses
     * its Rust plan, and only a changed watch state, network state or detail builds a new one.
     */
    @Test
    fun artworkRemapsReuseTheRustPlanAndOnlyRealInputChangesRebuildIt() {
        val movie = movieDetail(
            progressFile = "movie-file",
            cast = listOf(castCredit("actor-one", "Actor One", "Captain", profile = key("actor-profile", BrowseImageCategory.Profile))),
        )
        val result = DetailLoadResult.Movie(route(BrowseMediaType.Movie, movie.id, movie.libraryId), movie)
        val watch = WatchRepositoryState(media = mapOf(movie.id to WatchMediaProgress(movie.id, positionSeconds = 120.0, durationSeconds = 1_200.0)))
        val poster = key("poster", BrowseImageCategory.Poster)
        val builds = DetailPageMapper.planBuilds
        val first = DetailPageMapper.toPage(result, watchState = watch)
        val emissions = listOf(
            mapOf(poster to ImageResolution.Pending(key = poster, retryAfterMillis = 1_000, retryAtMillis = 2_000, stale = false, offlineMessage = null)),
            mapOf(poster to ImageResolution.Failed(key = poster, reason = "decode failed", retryable = true)),
        )
        val remapped = emissions.map { DetailPageMapper.toPage(result, watchState = watch, imageResolutions = it) }
        assertEquals("one plan for every artwork emission", builds + 1, DetailPageMapper.planBuilds)
        remapped.forEach { assertEquals(first.actions, it.actions) }
        assertTrue(remapped.last().hero.foreground?.imageState is DetailImageState.Failed)

        DetailPageMapper.toPage(result, watchState = watch.copy(media = emptyMap()))
        DetailPageMapper.toPage(result, watchState = watch, networkActionsEnabled = false)
        assertEquals(builds + 3, DetailPageMapper.planBuilds)
    }

    @Test
    fun watchRefreshFailureShowsStatusAndRetryWithoutDroppingPlaybackActions() {
        val movie = movieDetail(progressFile = "movie-file")
        val page = DetailPageMapper.toPage(
            DetailLoadResult.Movie(route(BrowseMediaType.Movie, movie.id, movie.libraryId), movie),
            watchState = WatchRepositoryState(lastError = "offline"),
        )

        assertEquals(DetailWatchStateKind.Unknown, page.watchState?.state)
        assertEquals("Watch progress unavailable.", page.watchState!!.message)
        assertFalse(page.metadata.any { it.kind == DetailMetadataKind.WatchState })
        val play = page.actions.single { it.kind == DetailPageActionKind.Play }
        assertTrue(play.enabled)
        assertEquals(movie.id, play.playbackContract?.logicalMediaId)
        assertEquals("movie-file", play.playbackContract?.targetMediaId)
        assertTrue(play.playbackContract?.startOver == true)
        assertTrue(page.actions.single { it.kind == DetailPageActionKind.RetryWatch }.enabled)
    }

    @Test
    fun imageStatesRepresentPendingFailedStaleAndNoArt() {
        val movie = movieDetail(progressFile = "movie-file")
        val page = DetailPageMapper.toPage(
            DetailLoadResult.Movie(route(BrowseMediaType.Movie, movie.id, movie.libraryId), movie),
            imageResolutions = mapOf(
                key("backdrop", BrowseImageCategory.Backdrop) to ImageResolution.Pending(
                    key = key("backdrop", BrowseImageCategory.Backdrop),
                    retryAfterMillis = 5_000,
                    retryAtMillis = 10_000,
                    stale = true,
                    offlineMessage = "server unreachable",
                ),
                key("poster", BrowseImageCategory.Poster) to ImageResolution.Failed(
                    key = key("poster", BrowseImageCategory.Poster),
                    reason = "decode failed",
                    retryable = true,
                ),
            ),
            libraryFreshness = LibraryFreshness.StaleOffline("server unreachable", itemCount = 4, lastSyncedAtMillis = null),
        )

        val backgroundState = page.hero.background.imageState
        val foregroundState = page.hero.foreground?.imageState
        assertTrue(backgroundState is DetailImageState.Pending)
        assertTrue(backgroundState.staleOffline)
        assertTrue(foregroundState is DetailImageState.Failed)
        assertEquals(DetailFreshnessKind.StaleOffline, page.recovery.freshness?.kind)

        val noArtPage = DetailPageMapper.toPage(
            DetailLoadResult.Movie(route(BrowseMediaType.Movie, "no-art", "library"), movie.copy(id = "no-art", images = DetailImageSet())),
        )
        assertTrue(noArtPage.hero.background.imageState is DetailImageState.NoArt)
        assertNull(noArtPage.hero.foreground)
    }

    @Test
    fun contractGatedRailsExposeUnavailableInsteadOfFalseEmptyStates() {
        val series = seriesDetail()
        val bundle = SeriesBundleDetail(
            series = series,
            seasons = emptyList(),
            episodesBySeason = emptyMap(),
            episodesAvailability = EpisodesAvailability.Unavailable("Episodes unavailable for this series bundle."),
        )
        val page = DetailPageMapper.toPage(
            DetailLoadResult.Series(route(BrowseMediaType.Series, series.id, series.libraryId), bundle),
            libraryFreshness = LibraryFreshness.ErrorRetryable("network down", RetryClassification.Retryable),
        )

        assertEquals(DetailRailState.Empty, page.rail(DetailRailKind.Seasons)?.state)
        assertEquals(DetailRailState.Unavailable, page.rail(DetailRailKind.Episodes)?.state)
        assertEquals(DetailRailState.Unavailable, page.rail(DetailRailKind.Cast)?.state)
        assertTrue(page.rails.none { it.title == "Recommendations" || it.title == "Similar" })
        assertEquals(DetailFreshnessKind.RecoverableError, page.recovery.freshness?.kind)
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.RetryWatch })
        assertTrue(page.recovery.actions.any { it.kind == DetailPageActionKind.RetryCache })
        assertTrue(page.recovery.actions.any { it.kind == DetailPageActionKind.ClearSelectedCache })
        assertTrue(page.recovery.actions.any { it.kind == DetailPageActionKind.ClearAllCache })
        assertTrue(page.recovery.actions.any { it.kind == DetailPageActionKind.ChangeServer })
        assertTrue(page.recovery.actions.any { it.kind == DetailPageActionKind.ResetConnection })
        assertTrue(page.recovery.actions.any { it.kind == DetailPageActionKind.Diagnostics })
    }

    @Test
    fun disabledPlaybackActionsCarryExplicitReasonsWithoutDroppingWatchActions() {
        val movie = movieDetail(progressFile = null)
        val page = DetailPageMapper.toPage(
            DetailLoadResult.Movie(route(BrowseMediaType.Movie, movie.id, movie.libraryId), movie),
            networkActionsEnabled = false,
            networkActionMessage = "Reconnect before playback.",
        )

        val play = page.actions.single { it.kind == DetailPageActionKind.Play }
        val markWatched = page.actions.single { it.kind == DetailPageActionKind.MarkWatched }
        val retryWatch = page.actions.single { it.kind == DetailPageActionKind.RetryWatch }

        assertFalse(play.enabled)
        assertEquals("Playback is unavailable because this movie does not have a playable file in the cache.", play.disabledReason)
        assertFalse(markWatched.enabled)
        assertEquals("Reconnect before playback.", markWatched.disabledReason)
        assertFalse(retryWatch.enabled)
        assertEquals("Reconnect before playback.", retryWatch.disabledReason)
    }

    @Test
    fun missingDetailPageKeepsItsRouteAndConnectionFactsWithOnlyTargetedRetry() {
        val missing = DetailLoadResult.Missing(
            route = route(BrowseMediaType.Season, "missing-season", "library"),
            title = "Season not cached",
            message = "Season not found in the selected cache.",
            selectedLibraryId = "library",
        )
        val page = DetailPageMapper.toPage(
            missing,
            libraryFreshness = LibraryFreshness.StaleOffline("server unreachable", itemCount = 12, lastSyncedAtMillis = null),
        )

        assertEquals(DetailPageKind.MissingDetail, page.kind)
        assertEquals("Season not cached", page.emptyState?.title)
        assertNull(page.overview)
        assertEquals(missing.route, page.route)
        assertTrue(page.hero.background.imageState is DetailImageState.NoArt)
        assertEquals(listOf(DetailPageActionKind.Back, DetailPageActionKind.RetryCache), page.recovery.actions.map { it.kind })
        assertEquals("Retry details", page.recovery.actions.single { it.kind == DetailPageActionKind.RetryCache }.label)
        assertEquals(DetailFreshnessKind.StaleOffline, page.recovery.freshness?.kind)
        assertTrue(requireNotNull(page.recovery.freshness).message.contains("server unreachable"))
    }

    @Test
    fun seriesPrefetchIncludesHeroAndBoundedVisibleRailImages() {
        val episodes = (1..20).map { index ->
            episodeDetail(
                id = "episode-$index",
                episodeNumber = index,
                images = DetailImageSet(still = key("still-$index", BrowseImageCategory.Episode)),
            )
        }
        val series = seriesDetail()
        val page = DetailPageMapper.toPage(
            DetailLoadResult.Series(
                route = route(BrowseMediaType.Series, series.id, series.libraryId),
                detail = SeriesBundleDetail(
                    series = series,
                    seasons = emptyList(),
                    episodesBySeason = episodes.groupBy { it.seasonNumber },
                    episodesAvailability = EpisodesAvailability.Available(episodes.size),
                ),
            ),
            prefetchPolicy = DetailImagePrefetchPolicy(visibleRailItemWindow = 5, maxImageKeys = 8),
        )

        assertTrue(page.imageKeys.contains(key("poster", BrowseImageCategory.Poster)))
        assertTrue(page.imageKeys.contains(key("backdrop", BrowseImageCategory.Backdrop)))
        (1..5).forEach { index ->
            assertTrue(page.imageKeys.contains(key("still-$index", BrowseImageCategory.Episode)))
        }
        assertFalse(page.imageKeys.contains(key("still-6", BrowseImageCategory.Episode)))
        assertTrue(page.imageKeys.size <= 8)
        assertEquals(5, page.imagePrefetch.visibleRailItemWindow)
    }

    @Test
    fun seriesWithActiveProgressAndNoCompletedEpisodesPreservesResumeAndPendingMutation() {
        val series = seriesDetail()
        val episode = episodeDetail()
        val result = DetailLoadResult.Series(
            route = route(BrowseMediaType.Series, series.id, series.libraryId),
            detail = SeriesBundleDetail(
                series = series,
                seasons = emptyList(),
                episodesBySeason = mapOf(1 to listOf(episode, episodeDetail("episode-2", 2))),
                episodesAvailability = EpisodesAvailability.Available(2),
            ),
        )
        val status = WatchSeriesStatus(
            tmdbSeriesId = 1234,
            totalEpisodes = 2,
            watched = 0,
            inProgress = 1,
            seasons = emptyMap(),
            nextEpisode = WatchNextEpisode(
                key = WatchEpisodeKey(1234, 1, 1),
                playableMediaId = episode.id,
                reason = "resume_in_progress",
            ),
            pendingMutation = true,
        )
        val page = DetailPageMapper.toPage(result, WatchRepositoryState(series = mapOf(1234L to status)))
        val watch = requireNotNull(page.watchState)
        val resume = page.actions.single { it.kind == DetailPageActionKind.Resume }

        assertEquals(DetailWatchStateKind.InProgress, watch.state)
        assertEquals(0f, watch.progress, 0f)
        assertEquals("0 of 2 watched; 1 in progress.", watch.message)
        assertTrue(watch.pendingMutation)
        assertEquals("0/2 watched · 1 in progress", page.metadata.single { it.kind == DetailMetadataKind.WatchState }.label)
        assertTrue(resume.enabled)
        assertEquals(episode.id, resume.playbackContract?.logicalMediaId)
        assertEquals(episode.fileId, resume.playbackContract?.targetMediaId)
        assertEquals(false, resume.playbackContract?.startOver)
        assertNull(resume.playbackContract?.startPositionSeconds)
        assertFalse(page.actions.single { it.kind == DetailPageActionKind.MarkWatched }.enabled)

        val settled = DetailPageMapper.toPage(
            result,
            WatchRepositoryState(series = mapOf(1234L to status.copy(pendingMutation = false))),
        )
        assertEquals(
            settled.actions.filter { it.playbackContract != null },
            page.actions.filter { it.playbackContract != null },
        )
        assertTrue(settled.actions.single { it.kind == DetailPageActionKind.MarkWatched }.enabled)
    }

    @Test
    fun seriesWatchPresentationDistinguishesUnwatchedPartialCompletedAndUnknown() {
        val series = seriesDetail()
        val result = DetailLoadResult.Series(
            route = route(BrowseMediaType.Series, series.id, series.libraryId),
            detail = SeriesBundleDetail(
                series = series,
                seasons = emptyList(),
                episodesBySeason = emptyMap(),
                episodesAvailability = EpisodesAvailability.Unavailable("Episodes unavailable."),
            ),
        )
        val status = WatchSeriesStatus(1234, 2, 0, 0, emptyMap(), null)
        fun mapped(watched: Int) = DetailPageMapper.toPage(
            result,
            WatchRepositoryState(series = mapOf(1234L to status.copy(watched = watched))),
        )

        val unwatched = mapped(0)
        assertEquals(DetailWatchStateKind.Unwatched, unwatched.watchState?.state)
        assertEquals("No episodes watched yet.", unwatched.watchState?.message)
        assertEquals("Unwatched", unwatched.metadata.single { it.kind == DetailMetadataKind.WatchState }.label)

        val partial = mapped(1)
        assertEquals(DetailWatchStateKind.InProgress, partial.watchState?.state)
        assertEquals(0.5f, requireNotNull(partial.watchState).progress, 0f)
        assertEquals("1/2 watched", partial.metadata.single { it.kind == DetailMetadataKind.WatchState }.label)

        val completed = mapped(2)
        assertEquals(DetailWatchStateKind.Watched, completed.watchState?.state)
        assertEquals(1f, requireNotNull(completed.watchState).progress, 0f)
        assertEquals("2 of 2 watched.", completed.watchState?.message)
        assertEquals("Watched", completed.metadata.single { it.kind == DetailMetadataKind.WatchState }.label)

        val unknown = DetailPageMapper.toPage(result, WatchRepositoryState(lastError = "offline"))
        assertEquals(DetailWatchStateKind.Unknown, unknown.watchState?.state)
        assertFalse(unknown.metadata.any { it.kind == DetailMetadataKind.WatchState })
        assertTrue(unknown.actions.any { it.kind == DetailPageActionKind.RetryWatch })
    }

    @Test
    fun seriesSeasonRailItemsNavigateToStandaloneSeasonRoutes() {
        val series = seriesDetail()
        val season = SeasonDetail(
            id = "season-1",
            seasonNumber = 1,
            title = "Season 1",
            overview = null,
            airDate = "2024-02-01",
            episodeCount = 2,
            runtimeMinutes = null,
            images = DetailImageSet(poster = key("season-poster", BrowseImageCategory.Poster)),
        )
        val route = route(BrowseMediaType.Series, series.id, series.libraryId)

        val page = DetailPageMapper.toPage(
            DetailLoadResult.Series(
                route = route,
                detail = SeriesBundleDetail(
                    series = series,
                    seasons = listOf(season),
                    episodesBySeason = emptyMap(),
                    episodesAvailability = EpisodesAvailability.Unavailable("Episodes unavailable."),
                ),
            ),
        )

        val itemRoute = page.rail(DetailRailKind.Seasons)?.items?.single()?.route
        assertEquals(BrowseMediaType.Season, itemRoute?.mediaType)
        assertEquals("season-1", itemRoute?.mediaId)
        assertEquals(route.libraryId, itemRoute?.libraryId)
    }

    @Test
    fun seasonPageBuildsSeasonSurfaceWithEpisodeRailAndWatchActions() {
        val series = seriesDetail()
        val season = SeasonDetail(
            id = "season-1",
            seasonNumber = 1,
            title = "Season 1",
            overview = "season overview",
            airDate = "2024-02-01",
            episodeCount = 2,
            runtimeMinutes = null,
            images = DetailImageSet(poster = key("season-poster", BrowseImageCategory.Poster)),
        )
        val episodes = listOf(
            episodeDetail(id = "episode-1", episodeNumber = 1, images = DetailImageSet(still = key("season-still-1", BrowseImageCategory.Episode))),
            episodeDetail(id = "episode-2", episodeNumber = 2, images = DetailImageSet(still = key("season-still-2", BrowseImageCategory.Episode))),
        )
        val page = DetailPageMapper.seasonPage(
            route = route(BrowseMediaType.Series, series.id, series.libraryId),
            series = series,
            season = season,
            episodes = episodes,
            watchState = WatchRepositoryState(
                series = mapOf(
                    1234L to WatchSeriesStatus(
                        tmdbSeriesId = 1234,
                        totalEpisodes = 2,
                        watched = 2,
                        inProgress = 0,
                        seasons = mapOf(
                            1 to WatchSeasonStatus(
                                seasonNumber = 1,
                                total = 2,
                                watched = 2,
                                inProgress = 0,
                                isCompleted = true,
                                episodes = emptyMap(),
                            ),
                        ),
                        nextEpisode = null,
                    ),
                ),
            ),
        )

        assertEquals(DetailPageKind.Season, page.kind)
        assertEquals(DetailWatchStateKind.Watched, page.watchState?.state)
        assertEquals(DetailRailState.Available, page.rail(DetailRailKind.Episodes)?.state)
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.MarkUnwatched && it.targetWatched == false })
        assertTrue(page.imageKeys.contains(key("season-poster", BrowseImageCategory.Poster)))
        assertTrue(page.imageKeys.contains(key("season-still-1", BrowseImageCategory.Episode)))
    }

    @Test
    fun episodePageMapsSiblingEpisodeAndGuestProfileRails() {
        val parent = seriesDetail(
            cast = listOf(castCredit("series-actor", "Series Actor", "Lead", profile = key("series-profile", BrowseImageCategory.Profile))),
        )
        val current = episodeDetail(
            id = "episode-2",
            episodeNumber = 2,
            images = DetailImageSet(still = key("still-2", BrowseImageCategory.Episode)),
            guestStars = listOf(castCredit("guest-one", "Guest One", "Guest", profile = key("guest-profile", BrowseImageCategory.Profile))),
        )
        val sibling = episodeDetail(
            id = "episode-1",
            episodeNumber = 1,
            images = DetailImageSet(still = key("still-1", BrowseImageCategory.Episode)),
        )
        val page = DetailPageMapper.toPage(
            DetailLoadResult.Episode(
                route = route(BrowseMediaType.Episode, current.id, current.libraryId),
                detail = current,
                parentSeries = parent,
                siblingEpisodes = listOf(sibling, current),
            ),
            watchState = WatchRepositoryState(
                series = mapOf(
                    1234L to WatchSeriesStatus(
                        tmdbSeriesId = 1234,
                        totalEpisodes = 2,
                        watched = 1,
                        inProgress = 1,
                        seasons = mapOf(
                            1 to WatchSeasonStatus(
                                seasonNumber = 1,
                                total = 2,
                                watched = 1,
                                inProgress = 1,
                                isCompleted = false,
                                episodes = mapOf(
                                    1 to WatchEpisodeStatus(WatchEpisodeState.Completed),
                                    2 to WatchEpisodeStatus(WatchEpisodeState.InProgress, progress = 0.5f),
                                ),
                            ),
                        ),
                        nextEpisode = null,
                    ),
                ),
            ),
        )

        assertEquals(DetailArtRole.Backdrop, page.hero.background.role)
        assertEquals(DetailArtRole.Still, page.hero.foreground?.role)
        assertEquals(key("still-2", BrowseImageCategory.Episode), page.hero.foreground?.requestKey)
        assertEquals(DetailRailState.Available, page.rail(DetailRailKind.SiblingEpisodes)?.state)
        assertEquals(2, page.rail(DetailRailKind.SiblingEpisodes)?.items?.size)
        assertEquals(DetailRailState.Available, page.rail(DetailRailKind.Cast)?.state)
        assertEquals(DetailRailState.Available, page.rail(DetailRailKind.GuestCast)?.state)
        assertTrue(page.imageKeys.contains(key("series-profile", BrowseImageCategory.Profile)))
        assertTrue(page.imageKeys.contains(key("still-1", BrowseImageCategory.Episode)))
        assertTrue(page.imageKeys.contains(key("still-2", BrowseImageCategory.Episode)))
        assertTrue(page.imageKeys.contains(key("guest-profile", BrowseImageCategory.Profile)))
        assertNotNull(page.watchState)
        assertEquals(DetailWatchStateKind.InProgress, page.watchState?.state)
    }

    @Test
    fun imageKeysMatchTheBuiltPageKeysInOrderForEveryDetailKind() {
        val policies = listOf(
            DetailImagePrefetchPolicy(),
            DetailImagePrefetchPolicy(visibleRailItemWindow = 5, maxImageKeys = 8),
            DetailImagePrefetchPolicy(visibleRailItemWindow = 3, maxImageKeys = 10),
            DetailImagePrefetchPolicy(visibleRailItemWindow = 0, maxImageKeys = 48),
            DetailImagePrefetchPolicy(visibleRailItemWindow = 12, maxImageKeys = 0),
            DetailImagePrefetchPolicy(visibleRailItemWindow = 100, maxImageKeys = 1_000),
        )
        val fixtures = parityFixtures()
        assertEquals(DetailImagePrefetchPolicy.DEFAULT_MAX_IMAGE_KEYS, DetailPageMapper.toPage(fixtures.getValue("series")).imageKeys.size)
        for ((name, result) in fixtures) for (policy in policies) {
            assertEquals("$name $policy", DetailPageMapper.toPage(result, prefetchPolicy = policy).imageKeys.toList(),
                DetailPageMapper.imageKeys(result, policy).toList())
        }
        assertEquals(DetailPageMapper.toPage(fixtures.getValue("movie")).imageKeys.toList(), DetailCache.imageKeys(fixtures.getValue("movie")).toList())
        assertTrue(DetailPageMapper.imageKeys(null).isEmpty())
        assertTrue(DetailPageMapper.imageKeys(fixtures.getValue("missing")).isEmpty())
    }

    @Test
    fun playbackActionsMatchTheBuiltPagePlaybackActionsAcrossWatchStates() {
        val fixtures = parityFixtures()
        val season = fixtures.getValue("season") as DetailLoadResult.Season
        val demand = seasonResumeDemand(season.route, season.episodes)
        val firstPlayable = season.episodes.first { it.fileId != null }
        val resume = WatchMediaProgress(firstPlayable.id, positionSeconds = 120.0, durationSeconds = 2_400.0)
        fun seriesStatus(watched: Int, next: WatchNextEpisode?, pending: Boolean = false) = WatchSeriesStatus(
            tmdbSeriesId = 1234, totalEpisodes = 4, watched = watched, inProgress = if (watched in 1..3) 1 else 0,
            seasons = mapOf(1 to WatchSeasonStatus(1, 4, watched, 0, watched >= 4,
                mapOf(2 to WatchEpisodeStatus(WatchEpisodeState.Completed), 3 to WatchEpisodeStatus(WatchEpisodeState.InProgress, 0.3f)))),
            nextEpisode = next, pendingMutation = pending,
        )
        val resumeNext = WatchNextEpisode(WatchEpisodeKey(1234, 1, 3), "file-episode-3", "resume_in_progress")
        val playNext = WatchNextEpisode(WatchEpisodeKey(1234, 1, 4), null, "next_unwatched")
        val media = { id: String, progress: WatchMediaProgress -> mapOf(id to progress) }
        val watchStates = buildList {
            add(WatchRepositoryState())
            add(WatchRepositoryState(lastError = "offline"))
            for (id in listOf("movie", "episode-3", firstPlayable.id)) {
                add(WatchRepositoryState(media = media(id, WatchMediaProgress(id))))
                add(WatchRepositoryState(media = media(id, WatchMediaProgress(id, positionSeconds = 300.0, durationSeconds = 1_200.0))))
                add(WatchRepositoryState(media = media(id, WatchMediaProgress(id, positionSeconds = 300.0, durationSeconds = 1_200.0, pendingMutation = true))))
                add(WatchRepositoryState(media = media(id, WatchMediaProgress.completed(id))))
            }
            add(WatchRepositoryState(series = mapOf(1234L to seriesStatus(0, null))))
            add(WatchRepositoryState(series = mapOf(1234L to seriesStatus(2, resumeNext))))
            add(WatchRepositoryState(series = mapOf(1234L to seriesStatus(2, playNext, pending = true))))
            add(WatchRepositoryState(series = mapOf(1234L to seriesStatus(4, null))))
            add(WatchRepositoryState(nextEpisodes = mapOf(1234L to resumeNext)))
            add(WatchRepositoryState(nextEpisodes = mapOf(1234L to playNext)))
            add(WatchRepositoryState(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Loading)))
            add(WatchRepositoryState(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Unavailable, message = "Season resume could not be checked.")))
            add(WatchRepositoryState(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Ready, demand.episodes.map { it.mediaId })))
            add(WatchRepositoryState(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Ready, listOf(resume.mediaId), resume),
                media = media(resume.mediaId, resume)))
            add(WatchRepositoryState(series = mapOf(1234L to seriesStatus(4, null)),
                parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Ready, demand.episodes.map { it.mediaId })))
        }
        val playbackKinds = setOf(DetailPageActionKind.Play, DetailPageActionKind.Resume, DetailPageActionKind.StartOver)
        var compared = 0
        for ((name, result) in fixtures) for (watch in watchStates) for ((enabled, message) in listOf(true to null, false to "Reconnect first.", false to null)) {
            val page = DetailPageMapper.toPage(result, watch, networkActionsEnabled = enabled, networkActionMessage = message)
            assertEquals("$name $watch $enabled", page.actions.filter { it.kind in playbackKinds },
                DetailPageMapper.playbackActions(result, watch, enabled, message))
            compared++
        }
        assertTrue(compared > 100)

        // Fixed expectations for the season resume branch, independent of the shared builders. With no
        // parent series the page adds no fallback series-status RetryWatch, so only the resume branch
        // decides whether RetryWatch appears.
        val orphan = DetailLoadResult.Season(season.route, null, season.season, season.episodes)
        val loading = WatchRepositoryState(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Loading))
        val checking = DetailPageMapper.playbackActions(orphan, loading, true, null).single()
        assertEquals(DetailPageActionKind.Play, checking.kind)
        assertEquals("Checking watch progress…", checking.label)
        assertFalse(checking.enabled)
        assertTrue(DetailPageMapper.toPage(orphan, loading).actions.none { it.kind == DetailPageActionKind.RetryWatch })
        val unavailable = WatchRepositoryState(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Unavailable,
            message = "Season resume could not be checked."))
        // D12: once progress is unavailable, an explicit Play from beginning plus Retry watch state.
        val failed = DetailPageMapper.playbackActions(orphan, unavailable, true, null).single()
        assertEquals("Play from beginning", failed.label)
        assertTrue(failed.enabled)
        assertTrue(failed.playbackContract!!.startOver)
        assertTrue(DetailPageMapper.toPage(orphan, unavailable).actions.any { it.kind == DetailPageActionKind.RetryWatch })
        // D12: the status note beside it is Rust's, carrying the read's explanation.
        assertEquals("Season resume could not be checked.", DetailPageMapper.toPage(orphan, unavailable).statusNote)
        assertNull(DetailPageMapper.toPage(orphan, loading).statusNote)
    }

    /**
     * D5 with D9 and D16: a movie's watch summary is Rust's item note, so it offers a resume
     * exactly when the actions do. Under the 30 s floor it says Play starts from the beginning,
     * and at the end of the known duration it counts as watched.
     */
    @Test
    fun watchSummaryOffersResumeExactlyWhenTheActionsDo() {
        val movie = movieDetail(progressFile = "movie-file")
        val result = DetailLoadResult.Movie(route(BrowseMediaType.Movie, movie.id, movie.libraryId), movie)
        fun page(position: Double, duration: Double) = DetailPageMapper.toPage(result,
            watchState = WatchRepositoryState(media = mapOf(movie.id to WatchMediaProgress(movie.id, positionSeconds = position, durationSeconds = duration))))

        val short = page(10.0, 6_000.0)
        assertEquals(DetailWatchStateKind.Unwatched, short.watchState?.state)
        assertEquals("Unwatched. Play starts from the beginning.", short.watchState?.message)
        assertTrue(short.actions.none { it.kind == DetailPageActionKind.Resume || it.kind == DetailPageActionKind.StartOver })

        val resumable = page(754.0, 3_600.0)
        assertEquals(DetailWatchStateKind.InProgress, resumable.watchState?.state)
        assertEquals("Resume from 12:34 (20% watched) or start over.", resumable.watchState?.message)
        assertTrue(resumable.actions.any { it.kind == DetailPageActionKind.Resume })

        val atEnd = page(6_000.0, 6_000.0)
        assertEquals(DetailWatchStateKind.Watched, atEnd.watchState?.state)
        assertEquals("Completed. Start over or mark unwatched if this state is wrong.", atEnd.watchState?.message)
        assertEquals("Play again", atEnd.actions.first { it.kind == DetailPageActionKind.Play }.label)
    }

    /** Detail fixtures with long rails, cross-rail duplicate art, missing art and unplayable items. */
    private fun parityFixtures(): Map<String, DetailLoadResult> {
        fun profile(prefix: String, index: Int) = when {
            index % 6 == 5 -> null
            index % 5 == 0 -> key("shared-profile-${index % 2}", BrowseImageCategory.Profile)
            else -> key("$prefix-profile-$index", BrowseImageCategory.Profile)
        }
        val cast = (0 until 16).map { castCredit("cast-$it", "Cast $it", "Role $it", profile("cast", it)) }
        val crew = (0 until 16).map { crewCredit("crew-$it", "Crew $it", "Job $it", profile("crew", it)) }
        val related = listOf(DetailRelatedMediaRef(1, "Related"))
        val movie = movieDetail(progressFile = "movie-file", cast = cast, crew = crew, recommendations = related, similar = related)
        val episodes = (1..30).map { number ->
            val images = when (number % 5) {
                0 -> DetailImageSet()
                1 -> DetailImageSet(poster = key("episode-poster-$number", BrowseImageCategory.Poster))
                2 -> DetailImageSet(still = key("still-${number % 7}", BrowseImageCategory.Episode))
                else -> DetailImageSet(still = key("still-$number", BrowseImageCategory.Episode))
            }
            episodeDetail(id = "episode-$number", episodeNumber = number, images = images,
                guestStars = (0 until number % 3).map { castCredit("guest-$number-$it", "Guest", "Guest role", profile("guest-$number", number + it)) })
                .copy(seasonNumber = 1 + (number - 1) / 12, fileId = if (number == 1) null else "file-episode-$number")
        }
        val seasons = (1..14).map { number ->
            SeasonDetail("season-$number", number, "Season $number", null, null, null, null,
                DetailImageSet(poster = when {
                    number == 3 || number == 13 -> null
                    number == 2 -> key("poster", BrowseImageCategory.Poster)
                    else -> key("season-poster-$number", BrowseImageCategory.Poster)
                }))
        }
        val series = seriesDetail(cast = cast.reversed(), crew = crew, recommendations = related)
        fun bundle(availability: EpisodesAvailability, list: List<EpisodeDetail> = episodes) =
            SeriesBundleDetail(series, seasons, list.groupBy { it.seasonNumber }.toSortedMap(), availability)
        val noBackdrop = series.copy(images = DetailImageSet(poster = key("poster", BrowseImageCategory.Poster)))
        val seasonOne = episodes.filter { it.seasonNumber == 1 }
        val current = episodes[5].copy(images = DetailImageSet(), guestStars = cast, crew = crew)
        fun route(type: BrowseMediaType, id: String) = route(type, id, "library")
        return linkedMapOf(
            "movie" to DetailLoadResult.Movie(route(BrowseMediaType.Movie, movie.id), movie),
            "movie-poster-only-no-file" to DetailLoadResult.Movie(route(BrowseMediaType.Movie, movie.id),
                movie.copy(fileId = null, images = DetailImageSet(poster = key("poster", BrowseImageCategory.Poster)))),
            "series" to DetailLoadResult.Series(route(BrowseMediaType.Series, series.id), bundle(EpisodesAvailability.Available(episodes.size))),
            "series-unavailable-episodes" to DetailLoadResult.Series(route(BrowseMediaType.Series, series.id),
                bundle(EpisodesAvailability.Unavailable("Episodes unavailable."))),
            "series-unplayable" to DetailLoadResult.Series(route(BrowseMediaType.Series, series.id),
                bundle(EpisodesAvailability.Available(2), episodes.take(2).map { it.copy(fileId = null) })),
            "series-no-tmdb" to DetailLoadResult.Series(route(BrowseMediaType.Series, series.id),
                bundle(EpisodesAvailability.Available(episodes.size)).copy(series = series.copy(tmdbId = null))),
            "season" to DetailLoadResult.Season(route(BrowseMediaType.Season, "season-1"), series, seasons[0], seasonOne),
            "season-null-parent-backdrop" to DetailLoadResult.Season(route(BrowseMediaType.Season, "season-3"), noBackdrop, seasons[2], seasonOne),
            "season-no-parent-no-episodes" to DetailLoadResult.Season(route(BrowseMediaType.Season, "season-2"), null, seasons[1], emptyList()),
            "season-unplayable" to DetailLoadResult.Season(route(BrowseMediaType.Season, "season-1"), series, seasons[0], seasonOne.take(1)),
            "episode" to DetailLoadResult.Episode(route(BrowseMediaType.Episode, current.id), current, series, episodes),
            "episode-null-parent-backdrop" to DetailLoadResult.Episode(route(BrowseMediaType.Episode, current.id), current, noBackdrop, episodes),
            "episode-no-parent" to DetailLoadResult.Episode(route(BrowseMediaType.Episode, episodes[2].id), episodes[2], null, emptyList()),
            "episode-unplayable" to DetailLoadResult.Episode(route(BrowseMediaType.Episode, episodes[0].id), episodes[0], series, seasonOne),
            "missing" to DetailLoadResult.Missing(route(BrowseMediaType.Movie, "missing"), "Missing", "Not cached.", "library"),
        )
    }

    private fun movieDetail(
        progressFile: String?,
        cast: List<DetailCastCredit> = emptyList(),
        crew: List<DetailCrewCredit> = emptyList(),
        recommendations: List<DetailRelatedMediaRef> = emptyList(),
        similar: List<DetailRelatedMediaRef> = emptyList(),
    ): MovieDetail = MovieDetail(
        id = "movie",
        libraryId = "library",
        title = "Cache Movie",
        overview = "cached overview",
        releaseDate = "2024-01-02",
        runtimeMinutes = 95,
        voteAverage = 7.5f,
        voteCount = 42,
        contentRating = "PG-13",
        genres = listOf("Drama"),
        tagline = "A cached story",
        status = "Released",
        tmdbId = 100,
        fileId = progressFile,
        fileName = progressFile?.let { "movie.mkv" },
        images = DetailImageSet(
            poster = key("poster", BrowseImageCategory.Poster),
            backdrop = key("backdrop", BrowseImageCategory.Backdrop),
            posterFallbackPath = "/poster.jpg",
            backdropFallbackPath = "/backdrop.jpg",
        ),
        cast = cast,
        crew = crew,
        recommendations = recommendations,
        similar = similar,
    )

    @Test
    fun artworkDemandFollowsNextUpSeasonAndRevealedEpisodeWindow() {
        val series = seriesDetail()
        val seasons = (1..2).map { number -> SeasonDetail("season-$number", number, "Season $number", null, null, 20, null,
            DetailImageSet(poster = key("season-$number-poster", BrowseImageCategory.Poster))) }
        val episodes = (1..2).associateWith { season -> (1..20).map { number ->
            episodeDetail(id = "s${season}e$number", episodeNumber = number,
                images = DetailImageSet(still = key("s${season}e$number-still", BrowseImageCategory.Episode)))
                .copy(seasonId = "season-$season", seasonNumber = season)
        } }
        val result = DetailLoadResult.Series(route(BrowseMediaType.Series, series.id, series.libraryId),
            SeriesBundleDetail(series, seasons, episodes, EpisodesAvailability.Available(40)))
        val watch = WatchRepositoryState(nextEpisodes = mapOf(1234L to WatchNextEpisode(
            WatchEpisodeKey(1234, 2, 17), "s2e17", "next up")))
        val policy = DetailImagePrefetchPolicy(visibleRailItemWindow = 5, maxImageKeys = 12)
        val page = DetailPageMapper.toPage(result, watch, prefetchPolicy = policy)
        assertEquals("season-2", page.seasonSelector?.selectedSeasonId)
        assertEquals("s2e17", page.rail(DetailRailKind.Episodes)?.items?.single { it.selected }?.stableId)
        val demand = DetailPageMapper.imageKeys(result, policy, watch)
        assertEquals(page.imageKeys.toList(), demand.toList())
        assertTrue(demand.contains(key("s2e17-still", BrowseImageCategory.Episode)))
        assertFalse(demand.contains(key("s2e1-still", BrowseImageCategory.Episode)))
        assertFalse(demand.contains(key("s1e17-still", BrowseImageCategory.Episode)))
        assertEquals(5, demand.count { it.category == BrowseImageCategory.Episode })
        assertTrue(demand.size <= policy.maxImageKeys)
        // A deliberate selector/Parent route overrides the default next-up season.
        val selected = result.copy(route = result.route.copy(selectedSeasonId = "season-1", selectedEpisodeId = "s1e19"))
        val selectedPage = DetailPageMapper.toPage(selected, watch, prefetchPolicy = policy)
        val selectedDemand = DetailPageMapper.imageKeys(selected, policy, watch)
        assertEquals(selectedPage.imageKeys, selectedDemand)
        assertTrue(selectedDemand.contains(key("s1e19-still", BrowseImageCategory.Episode)))
        assertFalse(selectedDemand.contains(key("s2e17-still", BrowseImageCategory.Episode)))
        assertEquals(DetailPageMapper.toPage(result, watch).imageKeys, DetailCache.imageKeys(result, watch))
    }

    @Test
    fun explicitSpecialsSeasonPlayHasItsOwnGateAndCannotBecomeSeriesNextUp() {
        val series = seriesDetail()
        val regular = episodeDetail(id = "regular").copy(seasonId = "season-1")
        val special = episodeDetail(id = "special").copy(seasonNumber = 0, seasonId = "specials")
        val season = SeasonDetail("season-1", 1, "Season 1", null, null, 1, null, DetailImageSet())
        val specials = season.copy(id = "specials", seasonNumber = 0, title = "Specials")
        val result = DetailLoadResult.Series(route(BrowseMediaType.Series, series.id, series.libraryId).copy(selectedSeasonId = "specials"),
            SeriesBundleDetail(series, listOf(specials, season), mapOf(0 to listOf(special), 1 to listOf(regular)), EpisodesAvailability.Available(2)))
        val page = DetailPageMapper.toPage(result)
        val selector = requireNotNull(page.seasonSelector)
        assertEquals(listOf("season-1", "specials"), selector.entries.map { it.stableId })
        assertEquals(listOf("special"), page.rail(DetailRailKind.Episodes)?.items?.map { it.stableId })
        assertEquals("regular", page.actions.first { it.kind == DetailPageActionKind.Play }.playbackContract?.logicalMediaId)
        val play = selector.actions.first { it.kind == DetailPageActionKind.Play }
        assertEquals("special", play.playbackContract?.logicalMediaId)
        val clock = com.ferrex.presentation.core.Now(0uL, 0L)
        val seasonOwner = com.ferrex.presentation.ffi.DetailPageHandle()
        val seasonRevision = seasonOwner.step(com.ferrex.presentation.core.DetailPageEvent.Show(requireNotNull(selector.playbackFacts)), clock).revision
        assertTrue(play.effect in seasonOwner.step(com.ferrex.presentation.core.DetailPageEvent.Activate(seasonRevision, requireNotNull(play.source)), clock).effects)
        // Once another season is shown, a tap made on the Specials' Play does nothing.
        val other = DetailPageMapper.toPage(result.copy(route = result.route.copy(selectedSeasonId = "season-1")),
            watchState = WatchRepositoryState(media = mapOf("regular" to WatchMediaProgress("regular", positionSeconds = 600.0, durationSeconds = 1800.0))))
        seasonOwner.step(com.ferrex.presentation.core.DetailPageEvent.Show(requireNotNull(other.seasonSelector?.playbackFacts)), clock)
        assertTrue(seasonOwner.step(com.ferrex.presentation.core.DetailPageEvent.Activate(seasonRevision, requireNotNull(play.source)), clock).effects.isEmpty())
    }

    @Test
    fun partialSpecialsWatchActionsKeepTheirOwnScopeWhenTheRegularSeriesIsCompleted() {
        val series = seriesDetail()
        val regular = episodeDetail(id = "regular").copy(seasonId = "season-1")
        val special = episodeDetail(id = "special").copy(seasonNumber = 0, seasonId = "specials")
        val season = SeasonDetail("season-1", 1, "Season 1", null, null, 1, null, DetailImageSet())
        val specials = season.copy(id = "specials", seasonNumber = 0, title = "Specials")
        val result = DetailLoadResult.Series(route(BrowseMediaType.Series, series.id, series.libraryId).copy(selectedSeasonId = "specials"),
            SeriesBundleDetail(series, listOf(specials, season), mapOf(0 to listOf(special), 1 to listOf(regular)), EpisodesAvailability.Available(2)))
        val status = WatchSeriesStatus(1234, 1, 1, 0, mapOf(
            1 to WatchSeasonStatus(1, 1, 1, 0, true, mapOf(1 to WatchEpisodeStatus(WatchEpisodeState.Completed))),
            0 to WatchSeasonStatus(0, 1, 0, 1, false, mapOf(1 to WatchEpisodeStatus(WatchEpisodeState.InProgress))),
        ), null)
        val page = DetailPageMapper.toPage(result, watchState = WatchRepositoryState(series = mapOf(1234L to status)))
        assertFalse(page.actions.any { it.kind == DetailPageActionKind.MarkWatched })
        assertTrue(page.actions.any { it.kind == DetailPageActionKind.MarkUnwatched && it.targetId == series.id })
        val selector = requireNotNull(page.seasonSelector)
        val marks = selector.actions.filter { it.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched) }
        assertEquals(2, marks.size)
        marks.forEach { assertEquals(com.ferrex.android.core.watch.BulkWatchScope.Season("specials"), it.bulkScope) }
        val mark = marks.single { it.kind == DetailPageActionKind.MarkWatched }
        val clock = com.ferrex.presentation.core.Now(0uL, 0L)
        val own = com.ferrex.presentation.ffi.DetailPageHandle()
        val ownRevision = own.step(com.ferrex.presentation.core.DetailPageEvent.Show(requireNotNull(selector.watchFacts)), clock).revision
        assertTrue(mark.effect in own.step(com.ferrex.presentation.core.DetailPageEvent.Activate(ownRevision, requireNotNull(mark.source)), clock).effects)
        val parent = com.ferrex.presentation.ffi.DetailPageHandle()
        val parentRevision = parent.step(com.ferrex.presentation.core.DetailPageEvent.Show(requireNotNull(page.detailFacts)), clock).revision
        assertFalse(mark.effect in parent.step(com.ferrex.presentation.core.DetailPageEvent.Activate(parentRevision, requireNotNull(mark.source)), clock).effects)
        assertEquals("Mark season watched", mark.label)
    }

    @Test
    fun shortSavedPositionCanBeClearedFromSeriesAndSelectedSeasonWithoutOfferingResume() {
        val series=seriesDetail()
        val episode=episodeDetail().copy(seasonId="season-1",runtimeMinutes=30)
        val season=SeasonDetail("season-1",1,"Season 1",null,null,1,30,DetailImageSet())
        val result=DetailLoadResult.Series(route(BrowseMediaType.Series,series.id,series.libraryId),
            SeriesBundleDetail(series,listOf(season),mapOf(1 to listOf(episode)),EpisodesAvailability.Available(1)))
        val status=WatchSeriesStatus(1234,1,0,0,mapOf(1 to WatchSeasonStatus(1,1,0,0,false,
            mapOf(1 to WatchEpisodeStatus(WatchEpisodeState.Unwatched)))),null)
        val page=DetailPageMapper.toPage(result,watchState=WatchRepositoryState(series=mapOf(1234L to status),
            media=mapOf(episode.id to WatchMediaProgress(episode.id,positionSeconds=10.0,durationSeconds=1800.0))))
        assertFalse(page.actions.any { it.kind==DetailPageActionKind.Resume })
        assertTrue(page.actions.any { it.kind==DetailPageActionKind.MarkUnwatched })
        val selected=requireNotNull(page.seasonSelector)
        assertTrue(selected.actions.any { it.kind==DetailPageActionKind.MarkUnwatched && it.bulkScope==com.ferrex.android.core.watch.BulkWatchScope.Season("season-1") })
        assertTrue(com.ferrex.presentation.ffi.detailPageView(requireNotNull(selected.playbackFacts)).actions
            .none { action -> action.kind==com.ferrex.presentation.core.DetailActionKind.Resume })
        val unavailable=page.withBulkWatchAvailability(false)
        val marks=(unavailable.actions+unavailable.seasonSelector!!.actions).filter { it.kind in setOf(DetailPageActionKind.MarkWatched,DetailPageActionKind.MarkUnwatched) }
        assertTrue(marks.isNotEmpty());assertTrue(marks.all { !it.enabled && it.disabledReason?.contains("available")==true })
        assertEquals(page.actions.filter { it.playbackContract!=null },unavailable.actions.filter { it.playbackContract!=null })
    }

    private fun seriesDetail(
        cast: List<DetailCastCredit> = emptyList(),
        crew: List<DetailCrewCredit> = emptyList(),
        recommendations: List<DetailRelatedMediaRef> = emptyList(),
        similar: List<DetailRelatedMediaRef> = emptyList(),
    ): SeriesDetail = SeriesDetail(
        id = "series",
        libraryId = "library",
        title = "Cache Series",
        overview = "series overview",
        firstAirDate = "2024-02-03",
        lastAirDate = null,
        availableSeasons = 1,
        availableEpisodes = 2,
        numberOfSeasons = 1,
        numberOfEpisodes = 2,
        voteAverage = 8.1f,
        voteCount = 88,
        contentRating = "TV-14",
        genres = listOf("Sci-Fi"),
        tagline = "Signal found",
        status = "Returning Series",
        inProduction = true,
        tmdbId = 1234,
        images = DetailImageSet(
            poster = key("poster", BrowseImageCategory.Poster),
            backdrop = key("backdrop", BrowseImageCategory.Backdrop),
        ),
        cast = cast,
        crew = crew,
        recommendations = recommendations,
        similar = similar,
    )

    private fun episodeDetail(
        id: String = "episode-1",
        episodeNumber: Int = 1,
        images: DetailImageSet = DetailImageSet(still = key("still", BrowseImageCategory.Episode)),
        guestStars: List<DetailCastCredit> = emptyList(),
    ): EpisodeDetail = EpisodeDetail(
        id = id,
        libraryId = "library",
        seriesId = "series",
        seasonNumber = 1,
        episodeNumber = episodeNumber,
        title = "Episode $episodeNumber",
        overview = "episode overview $episodeNumber",
        airDate = "2024-02-${episodeNumber.toString().padStart(2, '0')}",
        runtimeMinutes = 42,
        tmdbSeriesId = 1234,
        fileId = "file-$id",
        fileName = "$id.mkv",
        images = images,
        guestStars = guestStars,
    )

    private fun castCredit(
        personId: String,
        name: String,
        character: String,
        profile: ImageRequestKey?,
    ): DetailCastCredit = DetailCastCredit(
        personTmdbId = null,
        personId = personId,
        creditId = null,
        castId = null,
        name = name,
        originalName = null,
        character = character,
        order = 0,
        gender = null,
        knownForDepartment = "Acting",
        profileImages = DetailProfileImageSet(profile = profile),
    )

    private fun crewCredit(
        personId: String,
        name: String,
        job: String,
        profile: ImageRequestKey?,
    ): DetailCrewCredit = DetailCrewCredit(
        personTmdbId = null,
        personId = personId,
        creditId = null,
        name = name,
        job = job,
        department = job,
        gender = null,
        knownForDepartment = job,
        originalName = null,
        profileImages = DetailProfileImageSet(profile = profile),
    )

    private fun route(type: BrowseMediaType, id: String, libraryId: String): MediaRouteArgs = MediaRouteArgs(
        mediaType = type,
        mediaId = id,
        libraryId = libraryId,
        sourceSurface = BrowseSourceSurface.LibraryGrid,
    )

    private fun key(id: String, category: BrowseImageCategory): ImageRequestKey = ImageRequestKey(id, category)
}
