package com.ferrex.android.core.detail

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.cacheHealthSummary
import com.ferrex.android.core.mediaart.MediaArtGrounding
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.core.mediaart.MediaArtTargetIdentity
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.watch.WatchEpisodeState
import com.ferrex.android.core.watch.WatchEpisodeStatus
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchSeasonStatus
import com.ferrex.android.core.watch.WatchSeriesStatus
import com.ferrex.android.core.watch.WatchParentResumePhase
import com.ferrex.android.core.playback.toProgressFact
import com.ferrex.presentation.core.DetailFacts
import com.ferrex.presentation.core.DetailKind
import com.ferrex.presentation.ffi.detailPageView
import com.ferrex.presentation.core.DetailPageView
import com.ferrex.presentation.core.EpisodeProgress
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.presentation.core.ItemNote
import com.ferrex.presentation.core.PlaySubject
import com.ferrex.presentation.core.PlaybackFacts
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.StartRequest
import com.ferrex.presentation.core.WatchFacts
import com.ferrex.presentation.core.WatchKnowledge
import com.ferrex.presentation.ffi.progressRowFromSeconds

/**
 * Repository-free, shared model for Android phone and TV detail surfaces.
 *
 * Detail loaders continue to resolve cached movies/series/episodes. This layer normalizes the
 * resolved data into one render contract: hero art, overview/facts, watch and recovery actions,
 * explicit availability states, and bounded image prefetch keys for the visible detail surface.
 */
data class DetailPageModel(
    val stableKey: String,
    val kind: DetailPageKind,
    val route: MediaRouteArgs?,
    val title: String,
    val subtitle: String?,
    val overview: String?,
    val hero: DetailHero,
    val metadata: List<DetailMetadataItem>,
    val facts: List<DetailFactItem>,
    val watchState: DetailWatchState?,
    val actions: List<DetailPageAction>,
    val recovery: DetailRecoveryState,
    val rails: List<DetailRail>,
    val emptyState: DetailEmptyState? = null,
    val imagePrefetch: DetailImagePrefetchPlan,
    /** Rust's status note for the page's playback when its progress could not be read (D12). */
    val statusNote: String? = null,
    /** The facts behind its Rust actions: a host's DetailPage controller is shown them (I2). */
    val detailFacts: com.ferrex.presentation.core.DetailFacts? = null,
    val seasonSelector: DetailSeasonSelector? = null,
    val parentLinks: List<DetailParentLink> = emptyList(),
) {
    val imageKeys: Set<ImageRequestKey> get() = imagePrefetch.keys

    fun rail(kind: DetailRailKind): DetailRail? = rails.firstOrNull { it.kind == kind }

    fun actionsOf(kind: DetailPageActionKind): List<DetailPageAction> =
        (actions + recovery.actions).filter { it.kind == kind }
}

/** Reuse the exact decision and activation from the displayed Rust page.
 * A new episode's primary Play and a series' Play next both start at zero,
 * but only a dedicated episode page can offer an entirely cold start. */
internal fun DetailPageModel.storyCatchUp(loaded: DetailLoadResult? = null): DetailPageAction? {
    if (detailFacts == null || emptyState != null) return null
    val returning = (kind == DetailPageKind.Series || kind == DetailPageKind.Season) &&
        watchState?.state == DetailWatchStateKind.InProgress
    val episode = (loaded as? DetailLoadResult.Episode)?.takeIf { kind == DetailPageKind.Episode && route == it.route }
    return actions.firstOrNull { action ->
        val target = action.playbackContract ?: return@firstOrNull false
        when (action.source) {
            com.ferrex.presentation.core.DetailActionKind.Resume -> !target.startOver &&
                target.mediaType in setOf(BrowseMediaType.Movie, BrowseMediaType.Episode)
            com.ferrex.presentation.core.DetailActionKind.PlayNext -> returning && target.mediaType == BrowseMediaType.Episode
            com.ferrex.presentation.core.DetailActionKind.Play -> episode != null &&
                target.mediaType == BrowseMediaType.Episode && target.logicalMediaId == episode.detail.id &&
                target.targetMediaId == episode.detail.fileId && episode.hasEarlierEpisode()
            else -> false
        }
    }
}

private fun DetailLoadResult.Episode.hasEarlierEpisode(): Boolean {
    if (detail.seasonNumber <= 0 || detail.episodeNumber <= 0) return false
    if (detail.seasonNumber > 1 && earlierSeasonAvailable) return true
    return siblingEpisodes.any {
        it.libraryId == detail.libraryId && it.seriesId == detail.seriesId && it.id != detail.id &&
            !it.fileId.isNullOrBlank() && it.fileId != detail.fileId && it.seasonNumber > 0 && it.episodeNumber > 0 &&
            (it.seasonNumber < detail.seasonNumber ||
                it.seasonNumber == detail.seasonNumber && it.episodeNumber < detail.episodeNumber)
    }
}

data class DetailSeasonSelector(
    val selectedSeasonId: String,
    val selectedEpisodeId: String?,
    val entries: List<DetailRailItem>,
    val actions: List<DetailPageAction> = emptyList(),
    val playbackFacts: DetailFacts? = null,
    val watchFacts: DetailFacts? = null,
)
data class DetailParentLink(val label: String, val route: MediaRouteArgs)

enum class DetailPageKind {
    Movie,
    Series,
    Season,
    Episode,
    MissingDetail,
}

data class DetailHero(
    val background: DetailPageArt,
    val foreground: DetailPageArt?,
) {
    val imageKeys: List<ImageRequestKey> = listOfNotNull(background.requestKey, foreground?.requestKey)
}

data class DetailPageArt(
    val role: DetailArtRole,
    val label: String,
    val mediaArt: MediaArtObject?,
    val imageState: DetailImageState,
) {
    val requestKey: ImageRequestKey? get() = mediaArt?.requestKey
}

enum class DetailArtRole {
    Poster,
    Backdrop,
    Still,
    Profile,
    None,
}

sealed interface DetailImageState {
    val label: String
    val screenshotLabels: List<String>
    val staleOffline: Boolean

    data class Ready(
        override val label: String,
        override val staleOffline: Boolean,
        val offlineMessage: String? = null,
    ) : DetailImageState {
        override val screenshotLabels: List<String> = buildList {
            add(if (staleOffline) "Stale/offline" else "Manifest image")
            offlineMessage?.let { add("Offline: $it") }
        }
    }

    data class Pending(
        override val label: String,
        override val staleOffline: Boolean,
        val retryAfterMillis: Long? = null,
        val message: String = "Image manifest lookup pending.",
    ) : DetailImageState {
        override val screenshotLabels: List<String> = buildList {
            add("Pending")
            if (staleOffline) add("Stale/offline")
        }
    }

    data class Failed(
        override val label: String,
        override val staleOffline: Boolean,
        val reason: String,
        val retryable: Boolean,
    ) : DetailImageState {
        override val screenshotLabels: List<String> = buildList {
            add("Failed")
            if (staleOffline) add("Stale/offline")
        }
    }

    data class NoArt(
        override val label: String,
        val reason: String,
    ) : DetailImageState {
        override val staleOffline: Boolean = false
        override val screenshotLabels: List<String> = listOf("Missing artwork")
    }
}

data class DetailMetadataItem(
    val label: String,
    val tone: DetailTone = DetailTone.Neutral,
    val kind: DetailMetadataKind = DetailMetadataKind.Descriptive,
)

enum class DetailMetadataKind {
    Descriptive,
    WatchState,
    AudienceRating,
    Recovery,
}

data class DetailFactItem(
    val label: String,
    val value: String,
    val tone: DetailTone = DetailTone.Neutral,
)

enum class DetailTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Muted,
}

data class DetailWatchState(
    val scopeKey: String,
    val label: String,
    val state: DetailWatchStateKind,
    val progress: Float,
    val pendingMutation: Boolean,
    val message: String,
) {
    val watched: Boolean get() = state == DetailWatchStateKind.Watched
}

enum class DetailWatchStateKind {
    Unknown,
    Unwatched,
    InProgress,
    Watched,
    Unavailable,
}

data class DetailPageAction(
    val kind: DetailPageActionKind,
    val label: String,
    val role: DetailActionRole,
    val enabled: Boolean = true,
    val disabledReason: String? = null,
    val playbackContract: PlaybackRouteContract? = null,
    val targetId: String? = null,
    val targetWatched: Boolean? = null,
    val bulkScope: com.ferrex.android.core.watch.BulkWatchScope? = null,
    /** The Rust action it shows, and the effect Rust names for it: a tap is stepped as Activate (I2). */
    val source: com.ferrex.presentation.core.DetailActionKind? = null,
    val effect: com.ferrex.presentation.core.DetailEffect? = null,
) {
    init {
        require(enabled || !disabledReason.isNullOrBlank()) {
            "Disabled detail actions must explain why they are unavailable"
        }
    }
}

enum class DetailPageActionKind {
    Resume,
    Play,
    StartOver,
    ClearProgress,
    MarkWatched,
    MarkUnwatched,
    /** Undo the last manual watch write (D11). */
    UndoWatch,
    RetryWatch,
    RetryCache,
    ClearSelectedCache,
    ClearAllCache,
    ChangeServer,
    ResetConnection,
    Diagnostics,
    Back,
}

enum class DetailActionRole {
    Primary,
    Secondary,
    Retry,
    Cache,
    DestructiveReset,
    Diagnostics,
    Back,
}

data class DetailRecoveryState(
    val freshness: DetailFreshnessNotice?,
    val actions: List<DetailPageAction>,
)

data class DetailFreshnessNotice(
    val kind: DetailFreshnessKind,
    val title: String,
    val message: String,
)

enum class DetailFreshnessKind {
    Fresh,
    Empty,
    Syncing,
    StaleOffline,
    RecoverableError,
}

data class DetailEmptyState(
    val title: String,
    val message: String,
)

data class DetailRail(
    val stableKey: String,
    val kind: DetailRailKind,
    val title: String,
    val state: DetailRailState,
    val cardKind: DetailRailCardKind,
    val activationPolicy: DetailRailActivationPolicy,
    val items: List<DetailRailItem>,
    val emptyMessage: String? = null,
    val unavailableMessage: String? = null,
) {
    val isAvailable: Boolean get() = state == DetailRailState.Available
}

enum class DetailRailKind {
    Seasons,
    Episodes,
    SiblingEpisodes,
    Cast,
    GuestCast,
    Crew,
    Recommendations,
    Similar,
}

enum class DetailRailState {
    Available,
    Empty,
    Unavailable,
}

enum class DetailRailCardKind {
    Poster,
    Still,
    Profile,
    Text,
}

enum class DetailRailActivationPolicy {
    Disabled,
    Navigate,
    Play,
}

data class DetailRailItem(
    val stableId: String,
    val title: String,
    val subtitle: String?,
    val badge: String?,
    val progress: Float?,
    val art: DetailPageArt,
    val route: MediaRouteArgs? = null,
    val playbackContract: PlaybackRouteContract? = null,
    val playLabel: String? = null,
    val selected: Boolean = false,
    /** An episode's number and name, where its season is already named beside it. */
    val shortTitle: String? = null,
    val runtimeMinutes: Int? = null,
    /** A season's watched episodes, and how many it has. */
    val watchedOf: Pair<Int, Int>? = null,
    /** A profile list's stable id can be a credit or name. Only this id leads to a filmography. */
    val personTmdbId: Long? = null,
)

data class DetailImagePrefetchPolicy(
    val visibleRailItemWindow: Int = DEFAULT_VISIBLE_RAIL_ITEM_WINDOW,
    val maxImageKeys: Int = DEFAULT_MAX_IMAGE_KEYS,
) {
    init {
        require(visibleRailItemWindow >= 0) { "Visible rail item window must be non-negative" }
        require(maxImageKeys >= 0) { "Maximum image key count must be non-negative" }
    }

    companion object {
        const val DEFAULT_VISIBLE_RAIL_ITEM_WINDOW: Int = 12
        const val DEFAULT_MAX_IMAGE_KEYS: Int = 48
    }
}

data class DetailImagePrefetchPlan(
    val keys: Set<ImageRequestKey>,
    val visibleRailItemWindow: Int,
    val maxImageKeys: Int,
)

object DetailPageMapper {
    /** [id] as the UUID the shared controllers name media by. */
    internal fun presentationKey(id: String): String = runCatching { java.util.UUID.fromString(id) }.getOrElse {
        java.util.UUID.nameUUIDFromBytes(id.toByteArray())
    }.toString()

    fun toPage(
        result: DetailLoadResult,
        watchState: WatchRepositoryState = WatchRepositoryState(),
        libraryFreshness: LibraryFreshness? = null,
        imageResolutions: Map<ImageRequestKey, ImageResolution> = emptyMap(),
        networkActionsEnabled: Boolean = true,
        networkActionMessage: String? = null,
        prefetchPolicy: DetailImagePrefetchPolicy = DetailImagePrefetchPolicy(),
    ): DetailPageModel = when (result) {
        is DetailLoadResult.Movie -> moviePage(
            result = result,
            watchState = watchState,
            libraryFreshness = libraryFreshness,
            imageResolutions = imageResolutions,
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            prefetchPolicy = prefetchPolicy,
        )
        is DetailLoadResult.Series -> seriesPage(
            result = result,
            watchState = watchState,
            libraryFreshness = libraryFreshness,
            imageResolutions = imageResolutions,
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            prefetchPolicy = prefetchPolicy,
        )
        is DetailLoadResult.Season -> seasonPage(
            route = result.route,
            series = result.series,
            season = result.season,
            episodes = result.episodes,
            watchState = watchState,
            libraryFreshness = libraryFreshness,
            imageResolutions = imageResolutions,
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            prefetchPolicy = prefetchPolicy,
        )
        is DetailLoadResult.Episode -> episodePage(
            result = result,
            watchState = watchState,
            libraryFreshness = libraryFreshness,
            imageResolutions = imageResolutions,
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            prefetchPolicy = prefetchPolicy,
        )
        is DetailLoadResult.Missing -> missingPage(
            result = result,
            libraryFreshness = libraryFreshness,
            prefetchPolicy = prefetchPolicy,
        )
    }

    fun seasonPage(
        route: MediaRouteArgs,
        series: SeriesDetail?,
        season: SeasonDetail,
        episodes: List<EpisodeDetail>,
        watchState: WatchRepositoryState = WatchRepositoryState(),
        libraryFreshness: LibraryFreshness? = null,
        imageResolutions: Map<ImageRequestKey, ImageResolution> = emptyMap(),
        networkActionsEnabled: Boolean = true,
        networkActionMessage: String? = null,
        prefetchPolicy: DetailImagePrefetchPolicy = DetailImagePrefetchPolicy(),
    ): DetailPageModel {
        val seriesStatus = watchState.seriesStatus(series?.tmdbId)
        val seasonStatus = seriesStatus?.seasons?.get(season.seasonNumber)
        val pageKey = "season:${season.id}"
        val images = seasonHeroImages(series, season)
        val hero = heroFor(pageKey, season.title, images, imageResolutions)
        // Art-bearing rail order and contents must match DetailPageMapper.imageKeys (parity-tested).
        val rails = listOf(
            episodesRail(
                stableKey = "$pageKey:episodes",
                title = "Episodes",
                route = route,
                episodes = episodes,
                availability = if (episodes.isEmpty()) {
                    EpisodesAvailability.Unavailable("No episodes are cached for this season. Retry episodes to refresh the current series bundle.")
                } else {
                    EpisodesAvailability.Available(episodes.size)
                },
                watchState = watchState,
                seriesStatus = seriesStatus,
                imageResolutions = imageResolutions,
            ),
        )
        val plan = memo(listOf(series, season, episodes, watchState), listOf(route, networkActionsEnabled, networkActionMessage, sectionInputs(rails))) {
            seasonPlan(route, series, season, episodes, watchState, networkActionsEnabled, networkActionMessage, rails)
        }
        return page(
            stableKey = pageKey,
            kind = DetailPageKind.Season,
            route = route,
            title = season.title,
            subtitle = series?.title,
            overview = season.overview,
            hero = hero,
            metadata = seasonMetadata(season, seasonStatus),
            facts = seasonFacts(season),
            watchState = seasonWatchState(season, seasonStatus, series?.tmdbId, watchState.lastError),
            actions = plan.actions,
            detailFacts = plan.facts,
            recovery = plan.recovery(libraryFreshness),
            rails = plan.rails(rails),
            prefetchPolicy = prefetchPolicy,
            statusNote = plan.statusNote,
        ).copy(parentLinks = series?.let { parent ->
            com.ferrex.presentation.ffi.detailParentActions(com.ferrex.presentation.core.DetailParents(presentationKey(parent.id), parent.title, presentationKey(season.id), season.seasonNumber.toUInt(), null)).take(1).map { action ->
                DetailParentLink(action.label.en, route.copy(mediaType = BrowseMediaType.Series, mediaId = parent.id,
                    seriesId = parent.id, selectedSeasonId = season.id, navigateUp = true)) }
        }.orEmpty())
    }

    /**
     * The same ordered keys as `toPage(result, watchState, prefetchPolicy = prefetchPolicy).imageKeys`,
     * without building the page. Episode demand follows the effective season and the bounded window
     * revealed for its selected episode. Other rails start at their first item. Related-media rails
     * and missing details carry no artwork and contribute nothing.
     */
    fun imageKeys(
        result: DetailLoadResult?,
        prefetchPolicy: DetailImagePrefetchPolicy = DetailImagePrefetchPolicy(),
        watchState: WatchRepositoryState = WatchRepositoryState(),
    ): Set<ImageRequestKey> {
        val keys = PrefetchKeys(prefetchPolicy)
        when (result) {
            is DetailLoadResult.Movie -> {
                val movie = result.detail
                keys.hero(movie.images)
                keys.rail(movie.cast) { profileKey(it) }
                keys.rail(movie.crew) { profileKey(it) }
            }
            is DetailLoadResult.Series -> {
                val detail = result.detail
                val series = detail.series
                keys.hero(series.images)
                keys.rail(detail.seasons, ::seasonArtKey)
                if (detail.episodesAvailability !is EpisodesAvailability.Unavailable) {
                    val selection = seriesSelection(result, watchState)
                    keys.rail(revealedWindow(selection.episodes,
                        selection.episodes.indexOfFirst { it.id == selection.episodeId }, prefetchPolicy.visibleRailItemWindow), ::episodeArtKey)
                }
                keys.rail(series.cast) { profileKey(it) }
                keys.rail(guestStars(detail.episodes).asIterable()) { (_, credit) -> profileKey(credit) }
                keys.rail(series.crew) { profileKey(it) }
            }
            is DetailLoadResult.Season -> {
                keys.hero(seasonHeroImages(result.series, result.season))
                keys.rail(result.episodes, ::episodeArtKey)
            }
            is DetailLoadResult.Episode -> {
                val episode = result.detail
                keys.add(episodeHeroBackgroundKey(result.parentSeries))
                keys.add(episodeHeroForegroundKey(result.parentSeries, episode.images))
                val siblings = seasonSiblings(episode, result.siblingEpisodes)
                keys.rail(revealedWindow(siblings, siblings.indexOfFirst { it.id == episode.id },
                    prefetchPolicy.visibleRailItemWindow), ::episodeArtKey)
                keys.rail(result.parentSeries?.cast.orEmpty()) { profileKey(it) }
                keys.rail(episode.guestStars) { profileKey(it) }
                keys.rail(episode.crew) { profileKey(it) }
            }
            is DetailLoadResult.Missing, null -> Unit
        }
        return keys.ordered
    }

    /**
     * The Play/Resume/StartOver actions that [toPage] puts on this detail, without building the
     * page: the same per-kind builders, contracts, labels and disabled states.
     */
    fun playbackActions(
        result: DetailLoadResult,
        watchState: WatchRepositoryState,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
    ): List<DetailPageAction> = when (result) {
        is DetailLoadResult.Movie -> moviePlan(result, watchState, networkActionsEnabled, networkActionMessage, emptyList())
        is DetailLoadResult.Series -> seriesPlan(result, watchState, networkActionsEnabled, networkActionMessage, emptyList())
        is DetailLoadResult.Season -> seasonPlan(result.route, result.series, result.season, result.episodes, watchState,
            networkActionsEnabled, networkActionMessage, emptyList())
        is DetailLoadResult.Episode -> episodePlan(result, watchState, networkActionsEnabled, networkActionMessage, emptyList())
        is DetailLoadResult.Missing -> null
    }?.actions.orEmpty().filter { it.kind in PLAYBACK_KINDS }

    /** Mirrors [prefetchPlan]: hero keys first, then rail items in page order, deduped and capped. */
    private class PrefetchKeys(private val policy: DetailImagePrefetchPolicy) {
        val ordered = LinkedHashSet<ImageRequestKey>()
        private val full: Boolean get() = ordered.size >= policy.maxImageKeys

        fun add(key: ImageRequestKey?) {
            if (key != null && !full) ordered.add(key)
        }

        /** Items without art still occupy their slot in the visible window, as in the page. */
        fun <T> rail(items: Iterable<T>, key: (T) -> ImageRequestKey?) {
            var position = 0
            for (item in items) {
                if (position++ >= policy.visibleRailItemWindow || full) return
                add(key(item))
            }
        }
    }

    private fun PrefetchKeys.hero(images: DetailImageSet) {
        val background = heroBackgroundKey(images)
        add(background)
        add(heroForegroundKey(images, background))
    }

    private fun seasonHeroImages(series: SeriesDetail?, season: SeasonDetail): DetailImageSet = DetailImageSet(
        poster = season.images.poster ?: series?.images?.poster,
        backdrop = series?.images?.backdrop ?: season.images.backdrop,
        still = season.images.still,
        posterFallbackPath = season.images.posterFallbackPath ?: series?.images?.posterFallbackPath,
        backdropFallbackPath = series?.images?.backdropFallbackPath ?: season.images.backdropFallbackPath,
        stillFallbackPath = season.images.stillFallbackPath,
    )

    private fun heroBackgroundKey(images: DetailImageSet): ImageRequestKey? = images.backdrop ?: images.still ?: images.poster

    private fun heroForegroundKey(images: DetailImageSet, backgroundKey: ImageRequestKey?): ImageRequestKey? =
        images.poster?.takeIf { it != backgroundKey }

    private fun episodeHeroBackgroundKey(parentSeries: SeriesDetail?): ImageRequestKey? = parentSeries?.images?.backdrop

    private fun episodeHeroForegroundKey(parentSeries: SeriesDetail?, episodeImages: DetailImageSet): ImageRequestKey? =
        episodeImages.still ?: parentSeries?.images?.poster

    private fun episodeArtKey(episode: EpisodeDetail): ImageRequestKey? = episode.images.still ?: episode.images.poster

    private fun seasonArtKey(season: SeasonDetail): ImageRequestKey? = season.images.poster

    private fun profileKey(credit: DetailCastCredit): ImageRequestKey? = credit.profileImages.profile

    private fun profileKey(credit: DetailCrewCredit): ImageRequestKey? = credit.profileImages.profile

    private fun seasonSiblings(currentEpisode: EpisodeDetail, siblings: List<EpisodeDetail>): List<EpisodeDetail> =
        siblings.filter { it.seasonNumber == currentEpisode.seasonNumber }

    /** Series guest-cast rail items in page order; lazy so image keys read only the visible window. */
    private fun guestStars(episodes: List<EpisodeDetail>): Sequence<Pair<EpisodeDetail, DetailCastCredit>> =
        episodes.asSequence().flatMap { episode -> episode.guestStars.asSequence().map { credit -> episode to credit } }

    private val PLAYBACK_KINDS = setOf(DetailPageActionKind.Resume, DetailPageActionKind.Play, DetailPageActionKind.StartOver)

    /**
     * A plan's inputs: detail results and watch states by identity (they are the same objects
     * until their flows emit), everything else by value. Artwork is never an input, so a remap
     * for a new image resolution reuses the plan and makes no bridge call.
     */
    private class PlanKey(private val same: List<Any?>, private val equal: List<Any?>) {
        override fun equals(other: Any?): Boolean = other is PlanKey && same.size == other.same.size &&
            same.indices.all { same[it] === other.same[it] } && equal == other.equal
        override fun hashCode(): Int = same.fold(equal.hashCode()) { hash, value -> 31 * hash + System.identityHashCode(value) }
    }

    private const val MAX_PLANS = 16
    private val plans = object : LinkedHashMap<PlanKey, Plan>(MAX_PLANS, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<PlanKey, Plan>) = size > MAX_PLANS
    }

    /** Plans built so far; every build crosses the bridge, a reused plan does not. */
    @Volatile
    internal var planBuilds = 0L
        private set

    /** The plan for these inputs, built (with its bridge calls) only when they changed. */
    private fun memo(same: List<Any?>, equal: List<Any?>, build: () -> Plan): Plan {
        val key = PlanKey(same, equal)
        synchronized(plans) { plans[key] }?.let { return it }
        return build().also { plan -> synchronized(plans) { plans[key] = plan; planBuilds++ } }
    }

    /** What a plan reads of the rails: kinds, states and counts, never their artwork. */
    private fun sectionInputs(rails: List<DetailRail>): List<Any> = rails.map { Triple(it.kind, it.state, it.items.size) }

    /** One Rust view per page, with the host contracts its starts map onto (D10-D13). */
    private class Plan(
        val view: DetailPageView,
        /** The facts [view] was projected from, for a host's DetailPage controller (I2). */
        val facts: DetailFacts,
        val contracts: DetailPageActions.Contracts,
        val watchTarget: String?,
        val libraryId: String?,
        /** Rust's status note, where the host shows one: season progress unavailable (D12). */
        val statusNote: String? = null,
        val playbackEpisode: EpisodeDetail? = null,
        val playbackProgress: WatchMediaProgress? = null,
    ) {
        val actions: List<DetailPageAction> get() = DetailPageActions.actions(view, contracts, watchTarget).map { action ->
            val episode = playbackEpisode
            if (episode != null && (action.kind == DetailPageActionKind.Resume || action.kind == DetailPageActionKind.Play) &&
                action.source != com.ferrex.presentation.core.DetailActionKind.PlayFromBeginning &&
                (action.label.startsWith("Play") || action.label.startsWith("Resume"))) {
                action.copy(label = com.ferrex.presentation.ffi.episodePlayLabel(action.kind == DetailPageActionKind.Resume,
                    episode.seasonNumber.toUInt(), episode.episodeNumber.toUInt(), playbackProgress?.positionSeconds?.let { (it * 1000).toLong().toULong() }))
            } else action
        }
        /** Rails in Rust section order (D13), each with Rust's activation. */
        fun rails(rails: List<DetailRail>): List<DetailRail> = rails
            .map { it.copy(activationPolicy = DetailPageActions.railPolicy(view, it.kind, it.activationPolicy)) }
            .sortedBy { DetailPageActions.sectionIndex(view, it.kind) }
    }

    private fun Plan.recovery(libraryFreshness: LibraryFreshness?) = DetailRecoveryState(
        freshness = libraryFreshness?.toDetailFreshnessNotice(),
        actions = DetailPageActions.recovery(view, libraryId),
    )

    /** Movie and episode watch facts from the progress record (D11). */
    private fun mediaWatch(progress: WatchMediaProgress?, watched: Boolean?): WatchFacts = WatchFacts(
        knowledge = when {
            progress != null -> WatchKnowledge.Known(watched ?: progress.isCompleted, progress.hasServerState)
            watched != null -> WatchKnowledge.Known(watched, false)
            else -> WatchKnowledge.Unavailable
        },
        pending = progress?.pendingMutation == true,
        manual = true,
        clear = true,
        undo = false,
        failedWrite = false,
    )

    /** Series and season watch facts from the aggregate status, when the series has a TMDB id. */
    private fun aggregateWatch(tmdbId: Long?, watched: Boolean?, pending: Boolean, count: Int? = null, completed: Int = 0, inProgress: Int = 0): WatchFacts? = tmdbId?.let {
        WatchFacts(
            knowledge = if (count != null) WatchKnowledge.Partial(completed.toUInt(),count.toUInt(),inProgress.toUInt()) else watched?.let { WatchKnowledge.Known(it, false) } ?: WatchKnowledge.Unavailable,
            pending = pending,
            manual = watched != null,
            clear = false,
            undo = false,
            failedWrite = false,
        )
    }

    private fun moviePlan(
        result: DetailLoadResult.Movie,
        watchState: WatchRepositoryState,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        rails: List<DetailRail>,
    ): Plan {
        val movie = result.detail
        val progress = watchState.mediaProgress(movie.id)
        val resume = DetailRouteContracts.movieResume(movie, progress, result.route)
        val startOver = DetailRouteContracts.movieStartOver(movie, result.route)
        val facts = DetailPageActions.facts(
            kind = DetailKind.MOVIE,
            playback = PlaybackFacts.Item(progress.toProgressFact(), playable = startOver != null),
            watch = mediaWatch(progress, progress?.isCompleted),
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            recovery = DetailPageActions.recoveryKinds(result.route),
            rails = rails,
        )
        val view = detailPageView(facts)
        // Resume plays the resume route; every other start replays from the beginning.
        return Plan(view, facts, { _, start -> if (start is StartRequest.At) resume ?: startOver else startOver }, movie.id, result.route.libraryId)
    }

    private fun seriesPlan(
        result: DetailLoadResult.Series,
        watchState: WatchRepositoryState,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        rails: List<DetailRail>,
    ): Plan {
        val detail = result.detail
        val series = detail.series
        val seriesStatus = watchState.seriesStatus(series.tmdbId)
        val nextEpisode = seriesStatus?.nextEpisode ?: series.tmdbId?.let { watchState.nextEpisodes[it] }
        val nextContract = DetailRouteContracts.seriesNext(detail, nextEpisode, result.route, seriesStatus)
        val startOver = DetailRouteContracts.seriesStartOver(detail, result.route)
        // The server's next-up says whether it resumes; the label needs the local position.
        val resumeNext = nextEpisode?.reason.equals("resume_in_progress", ignoreCase = true)
        val nextFact = nextContract?.let { contract ->
            val local = watchState.mediaProgress(contract.logicalMediaId)
            when {
                !resumeNext -> ProgressFact.Absent
                local?.hasResumePosition == true -> local.toProgressFact()
                else -> ProgressFact.Unread
            }
        }
        val facts = DetailPageActions.facts(
            kind = DetailKind.SERIES,
            playback = PlaybackFacts.Episodes(
                next = nextFact,
                nextIsFirst = nextContract != null && nextContract.logicalMediaId == detail.firstPlayableEpisode?.id,
                hasFirst = startOver != null,
                serverResume = resumeNext,
                completed = seriesStatus?.isCompleted == true,
                progress = EpisodeProgress.Ready,
            ),
            watch = aggregateWatch(series.tmdbId, seriesStatus?.isCompleted, seriesStatus?.pendingMutation == true, seriesStatus?.totalEpisodes, seriesStatus?.watched ?: 0, seriesStatus?.inProgress ?: 0),
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            recovery = DetailPageActions.recoveryKinds(result.route),
            rails = rails,
        )
        val view = detailPageView(facts)
        return Plan(view, facts, { subject, _ -> if (subject == PlaySubject.NEXT) nextContract ?: startOver else startOver },
            series.id, result.route.libraryId,
            playbackEpisode = detail.episodes.firstOrNull { it.id == (nextContract ?: startOver)?.logicalMediaId },
            playbackProgress = (nextContract ?: startOver)?.logicalMediaId?.let(watchState::mediaProgress))
    }

    private fun seasonPlan(
        route: MediaRouteArgs,
        series: SeriesDetail?,
        season: SeasonDetail,
        episodes: List<EpisodeDetail>,
        watchState: WatchRepositoryState,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        rails: List<DetailRail>,
    ): Plan {
        val seriesStatus = watchState.seriesStatus(series?.tmdbId)
        val seasonStatus = seriesStatus?.seasons?.get(season.seasonNumber)
        val read = DetailRouteContracts.seasonResumeRead(route, episodes, watchState)
        val first = episodes.firstOrNull { it.playbackTargetId != null }
        val choice = DetailRouteContracts.seasonChoice(route, episodes, watchState)
        val progress = when {
            read?.complete == true -> EpisodeProgress.Ready
            read?.phase == WatchParentResumePhase.Unavailable -> EpisodeProgress.Unavailable(read.message)
            else -> EpisodeProgress.Loading
        }
        val facts = DetailPageActions.facts(
            kind = DetailKind.SEASON,
            playback = PlaybackFacts.Episodes(
                next = choice?.let { (_, chosen) -> chosen.toProgressFact() },
                nextIsFirst = choice != null && choice.first.id == first?.id,
                hasFirst = first != null,
                serverResume = false,
                completed = seasonStatus?.isCompleted == true,
                progress = progress,
            ),
            watch = aggregateWatch(series?.tmdbId, seasonStatus?.isCompleted, seriesStatus?.pendingMutation == true, seasonStatus?.total, seasonStatus?.watched ?: 0, seasonStatus?.inProgress ?: 0),
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            recovery = DetailPageActions.recoveryKinds(route),
            rails = rails,
        )
        val view = detailPageView(facts)
        val startFirst = first?.let { DetailRouteContracts.episodeStartOver(it, route) }
        return Plan(view, facts, { subject, start ->
            when {
                subject != PlaySubject.NEXT || choice == null -> startFirst
                start is StartRequest.At -> DetailRouteContracts.episodeResume(choice.first, choice.second, route)
                    ?: DetailRouteContracts.episodeStartOver(choice.first, route)
                else -> DetailRouteContracts.episodeStartOver(choice.first, route)
            }
        }, season.id, route.libraryId,
            statusNote = view.status?.en?.takeIf { progress is EpisodeProgress.Unavailable },
            playbackEpisode = choice?.first ?: first, playbackProgress = choice?.second)
    }

    private fun episodeSeriesStatus(result: DetailLoadResult.Episode, watchState: WatchRepositoryState): WatchSeriesStatus? =
        watchState.series.values.firstOrNull { status ->
            status.tmdbSeriesId == result.detail.tmdbSeriesId
        } ?: result.parentSeries?.tmdbId?.let(watchState::seriesStatus)

    /** Episode watched flag: direct progress wins, then the series aggregate's episode state. */
    private fun episodeWatched(progress: WatchMediaProgress?, episodeStatus: WatchEpisodeStatus?): Boolean? =
        progress?.isCompleted ?: episodeStatus?.let { it.state == WatchEpisodeState.Completed }

    private fun episodePlan(
        result: DetailLoadResult.Episode,
        watchState: WatchRepositoryState,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        rails: List<DetailRail>,
    ): Plan {
        val episode = result.detail
        val progress = watchState.mediaProgress(episode.id)
        val episodeStatus = episodeSeriesStatus(result, watchState)?.episodeStatus(episode.seasonNumber, episode.episodeNumber)
        val resume = DetailRouteContracts.episodeResume(episode, progress, result.route)
        val startOver = DetailRouteContracts.episodeStartOver(episode, result.route)
        val watched = episodeWatched(progress, episodeStatus)
        val fact = progress?.toProgressFact() ?: if (watched == true) {
            ProgressFact.Recorded(progressRowFromSeconds(0.0, 0.0, true, false))
        } else ProgressFact.Absent
        val facts = DetailPageActions.facts(
            kind = DetailKind.EPISODE,
            playback = PlaybackFacts.Item(fact, playable = startOver != null),
            watch = mediaWatch(progress, watched),
            networkActionsEnabled = networkActionsEnabled,
            networkActionMessage = networkActionMessage,
            recovery = DetailPageActions.recoveryKinds(result.route),
            rails = rails,
        )
        val view = detailPageView(facts)
        return Plan(view, facts, { _, start -> if (start is StartRequest.At) resume ?: startOver else startOver }, episode.id, result.route.libraryId,
            playbackEpisode = episode, playbackProgress = progress)
    }

    private fun moviePage(
        result: DetailLoadResult.Movie,
        watchState: WatchRepositoryState,
        libraryFreshness: LibraryFreshness?,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        prefetchPolicy: DetailImagePrefetchPolicy,
    ): DetailPageModel {
        val movie = result.detail
        val progress = watchState.mediaProgress(movie.id)
        val hero = heroFor("movie:${movie.id}", movie.title, movie.images, imageResolutions)
        // Art-bearing rail order and contents must match DetailPageMapper.imageKeys (parity-tested).
        val rails = listOf(
            castRail("movie:${movie.id}:cast", "Cast", DetailRailKind.Cast, movie.cast, imageResolutions),
            crewRail("movie:${movie.id}:crew", movie.crew, imageResolutions),
            relatedRail("movie:${movie.id}:recommendations", "Recommendations", DetailRailKind.Recommendations, movie.recommendations, imageResolutions),
            relatedRail("movie:${movie.id}:similar", "Similar", DetailRailKind.Similar, movie.similar, imageResolutions),
        )
        val plan = memo(listOf(result, watchState), listOf(networkActionsEnabled, networkActionMessage, sectionInputs(rails))) {
            moviePlan(result, watchState, networkActionsEnabled, networkActionMessage, rails)
        }
        return page(
            stableKey = "movie:${movie.id}",
            kind = DetailPageKind.Movie,
            route = result.route,
            title = movie.title,
            subtitle = movie.tagline,
            overview = movie.overview,
            hero = hero,
            metadata = movieMetadata(movie, progress),
            facts = movieFacts(movie),
            watchState = mediaWatchState(movie.id, "Movie watch state", progress, plan.view.itemNote, watchState.lastError),
            actions = plan.actions,
            detailFacts = plan.facts,
            recovery = plan.recovery(libraryFreshness),
            rails = plan.rails(rails),
            prefetchPolicy = prefetchPolicy,
        )
    }

    private data class SeriesSelection(
        val season: SeasonDetail?,
        val episodeId: String?,
        val episodes: List<EpisodeDetail>,
    )

    /** One effective selection for the page, reveal and lightweight artwork demand. */
    private fun seriesSelection(result: DetailLoadResult.Series, watchState: WatchRepositoryState): SeriesSelection {
        val detail = result.detail
        val series = detail.series
        val status = watchState.seriesStatus(series.tmdbId)
        val nextContract = DetailRouteContracts.seriesNext(detail,
            status?.nextEpisode ?: series.tmdbId?.let { watchState.nextEpisodes[it] }, result.route, status)
        val next = detail.episodes.firstOrNull { it.id == nextContract?.logicalMediaId }
        val season = detail.seasons.firstOrNull { it.id == result.route.selectedSeasonId }
            ?: detail.seasons.firstOrNull { it.seasonNumber == next?.seasonNumber }
            ?: detail.seasons.firstOrNull { it.seasonNumber != 0 } ?: detail.seasons.firstOrNull()
        val number = season?.seasonNumber ?: next?.seasonNumber
            ?: detail.episodes.firstOrNull { it.seasonNumber != 0 }?.seasonNumber ?: detail.episodes.firstOrNull()?.seasonNumber
        val episodes = detail.episodes.filter { it.seasonNumber == number }
        val episode = result.route.selectedEpisodeId?.takeIf { id -> episodes.any { it.id == id } }
            ?: next?.takeIf { it.seasonNumber == number }?.id
        return SeriesSelection(season, episode, episodes)
    }

    private fun <T> revealedWindow(items: List<T>, selectedIndex: Int, size: Int): List<T> =
        items.drop(selectedIndex.coerceAtLeast(0).coerceAtMost((items.size - size).coerceAtLeast(0))).take(size)

    private fun seriesPage(
        result: DetailLoadResult.Series,
        watchState: WatchRepositoryState,
        libraryFreshness: LibraryFreshness?,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        prefetchPolicy: DetailImagePrefetchPolicy,
    ): DetailPageModel {
        val detail = result.detail
        val series = detail.series
        val seriesStatus = watchState.seriesStatus(series.tmdbId)
        val hero = heroFor("series:${series.id}", series.title, series.images, imageResolutions)
        val selection = seriesSelection(result, watchState)
        val selectedSeason = selection.season
        val selectedEpisode = selection.episodeId
        val selectedEpisodes = selection.episodes.filter { it.playbackTargetId != null }.sortedBy { it.episodeNumber }
        val selectedRows = selectedEpisodes.mapIndexed { index, episode -> com.ferrex.presentation.core.EpisodeRow(episode.seasonNumber.toUInt(), episode.episodeNumber.toUInt(),
            com.ferrex.android.core.playback.episodeRowKey(index), when (seriesStatus?.episodeStatus(episode.seasonNumber, episode.episodeNumber)?.state) {
                WatchEpisodeState.Completed -> EpisodeWatch.COMPLETED
                WatchEpisodeState.InProgress -> EpisodeWatch.IN_PROGRESS
                else -> watchState.mediaProgress(episode.id)?.episodeWatch ?: EpisodeWatch.UNWATCHED
            }) }
        val seasonTarget = com.ferrex.android.core.playback.episodeRowIndex(com.ferrex.android.core.playback.nextEpisodeOf(selectedRows, null))?.let(selectedEpisodes::getOrNull)
            ?: selectedEpisodes.firstOrNull { it.seasonNumber == 0 }
        val seasonProgress = seasonTarget?.let { watchState.mediaProgress(it.id) }
        val seasonFirst = selectedEpisodes.firstOrNull()
        val seasonFacts = DetailPageActions.facts(DetailKind.SEASON, PlaybackFacts.Episodes(
            next = seasonTarget?.let { seasonProgress.toProgressFact() },
            nextIsFirst = seasonTarget != null && seasonTarget.id == seasonFirst?.id,
            hasFirst = seasonFirst != null,
            serverResume = false,
            completed = selectedEpisodes.isNotEmpty() && selectedRows.all { it.watch == EpisodeWatch.COMPLETED },
            progress = EpisodeProgress.Ready,
        ), null, networkActionsEnabled, networkActionMessage, emptyList(), emptyList())
        val seasonPlan = Plan(detailPageView(seasonFacts), seasonFacts, { subject, start ->
            (if (subject == PlaySubject.FIRST) seasonFirst else seasonTarget)?.let { target -> when (start) {
                is StartRequest.FromBeginning -> DetailRouteContracts.episodeStartOver(target, result.route)
                is StartRequest.At -> DetailRouteContracts.episodeResume(target, seasonProgress, result.route)
                else -> DetailRouteContracts.episodeServerResume(target, result.route)
            } }
        }, null, result.route.libraryId, playbackEpisode = seasonTarget, playbackProgress = seasonProgress)
        val selectedStatus = selectedSeason?.seasonNumber?.let { seriesStatus?.seasons?.get(it) }
        val seasonWatchFacts = aggregateWatch(series.tmdbId, selectedStatus?.isCompleted,
            seriesStatus?.pendingMutation == true, selectedStatus?.total, selectedStatus?.watched ?: 0,
            selectedStatus?.inProgress ?: 0)?.let {
            DetailPageActions.watchFacts(DetailKind.SEASON, it, networkActionsEnabled, networkActionMessage)
        }
        val seasonWatchActions = selectedSeason?.let { season -> seasonWatchFacts?.let { facts ->
            memo(listOf(result, watchState), listOf("season-watch", season.id, networkActionsEnabled, networkActionMessage)) {
                Plan(detailPageView(facts), facts, { _, _ -> null }, season.id, result.route.libraryId)
            }.actions.filter { it.effect is com.ferrex.presentation.core.DetailEffect.Watch }.map { action ->
                action.copy(bulkScope = com.ferrex.android.core.watch.BulkWatchScope.Season(season.id))
            }
        } }.orEmpty()

        // Art-bearing rail order and contents must match DetailPageMapper.imageKeys (parity-tested).
        val rails = listOf(
            seasonsRail("series:${series.id}:seasons", result.route, detail.seasons, seriesStatus, imageResolutions),
            episodesRail(
                stableKey = "series:${series.id}:episodes",
                title = "Episodes",
                route = result.route,
                episodes = selection.episodes,
                availability = detail.episodesAvailability,
                watchState = watchState,
                seriesStatus = seriesStatus,
                imageResolutions = imageResolutions,
            ),
            castRail("series:${series.id}:cast", "Cast", DetailRailKind.Cast, series.cast, imageResolutions),
            guestCastRail("series:${series.id}:guest-cast", guestStars(detail.episodes).toList(), imageResolutions),
            crewRail("series:${series.id}:crew", series.crew, imageResolutions),
            relatedRail("series:${series.id}:recommendations", "Recommendations", DetailRailKind.Recommendations, series.recommendations, imageResolutions),
            relatedRail("series:${series.id}:similar", "Similar", DetailRailKind.Similar, series.similar, imageResolutions),
        )
        val plan = memo(listOf(result, watchState), listOf(networkActionsEnabled, networkActionMessage, sectionInputs(rails))) {
            seriesPlan(result, watchState, networkActionsEnabled, networkActionMessage, rails)
        }
        val displayedRails = plan.rails(rails).map { rail -> if (rail.kind == DetailRailKind.Episodes)
            rail.copy(items = rail.items.map { it.copy(selected = it.stableId == selectedEpisode) }) else rail }
        return page(
            stableKey = "series:${series.id}",
            kind = DetailPageKind.Series,
            route = result.route,
            title = series.title,
            subtitle = series.tagline,
            overview = series.overview,
            hero = hero,
            metadata = seriesMetadata(series, seriesStatus),
            facts = seriesFacts(series),
            watchState = seriesWatchState(series, seriesStatus, watchState.lastError),
            actions = plan.actions,
            detailFacts = plan.facts,
            recovery = plan.recovery(libraryFreshness),
            rails = displayedRails,
            prefetchPolicy = prefetchPolicy,
        ).copy(seasonSelector = selectedSeason?.let { DetailSeasonSelector(it.id, selectedEpisode, rails.first().items,
            seasonPlan.actions.filter { action -> action.effect is com.ferrex.presentation.core.DetailEffect.Play } + seasonWatchActions,
            seasonFacts, seasonWatchFacts) })
    }

    private fun episodePage(
        result: DetailLoadResult.Episode,
        watchState: WatchRepositoryState,
        libraryFreshness: LibraryFreshness?,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        prefetchPolicy: DetailImagePrefetchPolicy,
    ): DetailPageModel {
        val episode = result.detail
        val progress = watchState.mediaProgress(episode.id)
        val seriesStatus = episodeSeriesStatus(result, watchState)
        val episodeStatus = seriesStatus?.episodeStatus(episode.seasonNumber, episode.episodeNumber)
        val hero = episodeHeroFor(
            pageKey = "episode:${episode.id}",
            title = episode.title,
            parentSeries = result.parentSeries,
            episodeImages = episode.images,
            imageResolutions = imageResolutions,
        )
        // Art-bearing rail order and contents must match DetailPageMapper.imageKeys (parity-tested).
        val rails = listOf(
            siblingEpisodesRail(
                stableKey = "episode:${episode.id}:siblings",
                currentEpisode = episode,
                route = result.route,
                siblings = result.siblingEpisodes,
                watchState = watchState,
                seriesStatus = seriesStatus,
                imageResolutions = imageResolutions,
            ),
            castRail("episode:${episode.id}:series-cast", "Series cast", DetailRailKind.Cast, result.parentSeries?.cast.orEmpty(), imageResolutions),
            castRail("episode:${episode.id}:guest-stars", "Guest stars", DetailRailKind.GuestCast, episode.guestStars, imageResolutions),
            crewRail("episode:${episode.id}:crew", episode.crew, imageResolutions),
        )
        val plan = memo(listOf(result, watchState), listOf(networkActionsEnabled, networkActionMessage, sectionInputs(rails))) {
            episodePlan(result, watchState, networkActionsEnabled, networkActionMessage, rails)
        }
        return page(
            stableKey = "episode:${episode.id}",
            kind = DetailPageKind.Episode,
            route = result.route,
            title = episode.title,
            subtitle = result.parentSeries?.title?.let { "$it • S${episode.seasonNumber} E${episode.episodeNumber}" }
                ?: "S${episode.seasonNumber} E${episode.episodeNumber}",
            overview = episode.overview,
            hero = hero,
            metadata = episodeMetadata(episode, progress, episodeStatus),
            facts = episodeFacts(episode),
            watchState = episodeWatchState(episode, progress, episodeStatus, plan.view.itemNote, watchState.lastError),
            actions = plan.actions,
            detailFacts = plan.facts,
            recovery = plan.recovery(libraryFreshness),
            rails = plan.rails(rails),
            prefetchPolicy = prefetchPolicy,
        ).copy(parentLinks = episode.seasonId?.let { season ->
            // An episode reached as a sibling keeps replaceEpisode on its route; Up is never a sibling step.
            val parent = result.route.copy(mediaType = BrowseMediaType.Series, mediaId = episode.seriesId,
                seriesId = episode.seriesId, selectedSeasonId = season, selectedEpisodeId = episode.id, navigateUp = true, replaceEpisode = false)
            com.ferrex.presentation.ffi.detailParentActions(com.ferrex.presentation.core.DetailParents(
                presentationKey(episode.seriesId), result.parentSeries?.title ?: "Series", presentationKey(season), episode.seasonNumber.toUInt(), presentationKey(episode.id)))
                .map { action -> DetailParentLink(action.label.en, parent) }
        }.orEmpty())
    }

    private fun missingPage(
        result: DetailLoadResult.Missing,
        libraryFreshness: LibraryFreshness?,
        prefetchPolicy: DetailImagePrefetchPolicy,
    ): DetailPageModel {
        val noArt = noArt("No detail artwork", "Detail artwork is unavailable because the detail record is missing.")
        val facts = DetailPageActions.facts(
            kind = DetailKind.MISSING,
            playback = PlaybackFacts.NoPlayback,
            watch = null,
            networkActionsEnabled = true,
            networkActionMessage = null,
            recovery = DetailPageActions.recoveryKinds(result.route),
            rails = emptyList(),
        )
        val view = detailPageView(facts)
        return page(
            stableKey = "missing:${result.route.stableKey}",
            kind = DetailPageKind.MissingDetail,
            route = result.route,
            title = result.title,
            subtitle = result.route.mediaType.displayName,
            overview = null,
            hero = DetailHero(background = noArt, foreground = null),
            metadata = listOf(
                DetailMetadataItem(result.route.mediaType.displayName),
                DetailMetadataItem("Recoverable", tone = DetailTone.Warning, kind = DetailMetadataKind.Recovery),
            ),
            facts = emptyList(),
            watchState = null,
            actions = emptyList(),
            detailFacts = facts,
            recovery = DetailRecoveryState(
                freshness = libraryFreshness?.toDetailFreshnessNotice(),
                actions = DetailPageActions.recovery(view, result.route.libraryId),
            ),
            rails = emptyList(),
            emptyState = DetailEmptyState(result.title, "This item is unavailable. Retry details or go back."),
            prefetchPolicy = prefetchPolicy,
        )
    }

    private fun page(
        stableKey: String,
        kind: DetailPageKind,
        route: MediaRouteArgs?,
        title: String,
        subtitle: String?,
        overview: String?,
        hero: DetailHero,
        metadata: List<DetailMetadataItem>,
        facts: List<DetailFactItem>,
        watchState: DetailWatchState?,
        actions: List<DetailPageAction>,
        detailFacts: DetailFacts? = null,
        recovery: DetailRecoveryState,
        rails: List<DetailRail>,
        emptyState: DetailEmptyState? = null,
        prefetchPolicy: DetailImagePrefetchPolicy,
        statusNote: String? = null,
    ): DetailPageModel = DetailPageModel(
        stableKey = stableKey,
        kind = kind,
        route = route,
        title = title,
        subtitle = subtitle,
        overview = overview,
        hero = hero,
        metadata = metadata,
        facts = facts,
        watchState = watchState,
        actions = actions,
        recovery = recovery,
        rails = rails,
        emptyState = emptyState,
        imagePrefetch = prefetchPlan(hero, rails, prefetchPolicy),
        statusNote = statusNote,
        detailFacts = detailFacts,
    )

    private fun prefetchPlan(
        hero: DetailHero,
        rails: List<DetailRail>,
        policy: DetailImagePrefetchPolicy,
    ): DetailImagePrefetchPlan {
        val ordered = LinkedHashSet<ImageRequestKey>()
        hero.imageKeys.forEach { key ->
            if (ordered.size < policy.maxImageKeys) ordered.add(key)
        }
        rails.forEach { rail ->
            revealedWindow(rail.items, rail.items.indexOfFirst { it.selected }, policy.visibleRailItemWindow).forEach { item ->
                val key = item.art.requestKey ?: return@forEach
                if (ordered.size < policy.maxImageKeys) ordered.add(key)
            }
        }
        return DetailImagePrefetchPlan(
            keys = ordered,
            visibleRailItemWindow = policy.visibleRailItemWindow,
            maxImageKeys = policy.maxImageKeys,
        )
    }

    private fun LibraryFreshness.toDetailFreshnessNotice(): DetailFreshnessNotice = when (this) {
        LibraryFreshness.Empty -> DetailFreshnessNotice(
            kind = DetailFreshnessKind.Empty,
            title = "Library cache is empty",
            message = "${cacheHealthSummary()} Retry cache sync or change server/reset connection to recover details.",
        )
        LibraryFreshness.Syncing -> DetailFreshnessNotice(
            kind = DetailFreshnessKind.Syncing,
            title = "Syncing library cache",
            message = "${cacheHealthSummary()} Cached details stay mounted while the detail cache refreshes.",
        )
        is LibraryFreshness.Fresh -> DetailFreshnessNotice(
            kind = DetailFreshnessKind.Fresh,
            title = "Library cache is fresh",
            message = "${cacheHealthSummary()} Available for this server and user.",
        )
        is LibraryFreshness.StaleOffline -> DetailFreshnessNotice(
            kind = DetailFreshnessKind.StaleOffline,
            title = "Stale/offline library cache",
            message = "${cacheHealthSummary()} Reason: $message",
        )
        is LibraryFreshness.SeriesCacheIncomplete -> DetailFreshnessNotice(
            kind = if (syncInProgress || paused) DetailFreshnessKind.Syncing else DetailFreshnessKind.StaleOffline,
            title = when { syncInProgress -> "Loading series cache"; paused -> "Series sync paused"; else -> "Series cache is incomplete" },
            message = "${cacheHealthSummary()} " + if (syncInProgress) message else "Retry continues this series cache repair. Reason: $message",
        )
        is LibraryFreshness.CorruptRebuilding -> DetailFreshnessNotice(
            kind = DetailFreshnessKind.RecoverableError,
            title = "Corrupt cache needs rebuild",
            message = "${cacheHealthSummary()} $message",
        )
        is LibraryFreshness.ErrorRetryable -> DetailFreshnessNotice(
            kind = DetailFreshnessKind.RecoverableError,
            title = "Library sync failed",
            message = "${cacheHealthSummary()} $message",
        )
    }

    private fun heroFor(
        pageKey: String,
        title: String,
        images: DetailImageSet,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailHero {
        val backgroundKey = heroBackgroundKey(images)
        val backgroundFallback = images.fallbackPathFor(backgroundKey)
        val background = artFor(
            key = backgroundKey,
            fallbackPath = backgroundFallback,
            label = "$title hero art",
            surfaceKey = pageKey,
            itemKey = "hero",
            imageResolutions = imageResolutions,
            grounding = MediaArtGrounding.Flat,
        )
        val foregroundKey = heroForegroundKey(images, backgroundKey)
        val foreground = foregroundKey?.let { key ->
            artFor(
                key = key,
                fallbackPath = images.fallbackPathFor(key),
                label = "$title poster",
                surfaceKey = pageKey,
                itemKey = "poster",
                imageResolutions = imageResolutions,
                grounding = MediaArtGrounding.TheaterPlateContactShadow,
            )
        }
        return DetailHero(background = background, foreground = foreground)
    }

    private fun episodeHeroFor(
        pageKey: String,
        title: String,
        parentSeries: SeriesDetail?,
        episodeImages: DetailImageSet,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailHero {
        val backgroundKey = episodeHeroBackgroundKey(parentSeries)
        val background = if (backgroundKey != null) {
            artFor(
                key = backgroundKey,
                fallbackPath = parentSeries?.images?.backdropFallbackPath,
                label = "${parentSeries?.title ?: title} backdrop",
                surfaceKey = pageKey,
                itemKey = "hero",
                imageResolutions = imageResolutions,
                grounding = MediaArtGrounding.Flat,
            )
        } else {
            noArt(
                label = "$title backdrop",
                reason = "Episode backdrop is unavailable; Theater Plate uses a generated fallback while the episode still remains foreground.",
            )
        }
        val foregroundKey = episodeHeroForegroundKey(parentSeries, episodeImages)
        val foreground = foregroundKey?.let { key ->
            val stillForeground = key == episodeImages.still
            artFor(
                key = key,
                fallbackPath = if (stillForeground) episodeImages.stillFallbackPath else parentSeries?.images?.posterFallbackPath,
                label = if (stillForeground) "$title still" else "${parentSeries?.title ?: title} poster",
                surfaceKey = pageKey,
                itemKey = if (stillForeground) "still" else "poster",
                imageResolutions = imageResolutions,
                grounding = MediaArtGrounding.TheaterPlateContactShadow,
            )
        }
        return DetailHero(background = background, foreground = foreground)
    }

    private fun artFor(
        key: ImageRequestKey?,
        fallbackPath: String?,
        label: String,
        surfaceKey: String,
        itemKey: String,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
        grounding: MediaArtGrounding = MediaArtGrounding.CardObject,
    ): DetailPageArt {
        if (key == null) return noArt(label, "$label is not present in the cached detail contract.")
        val mediaArt = MediaArtObject.forCategory(
            category = key.category,
            request = MediaArtRequest(key = key, publicFallbackPath = fallbackPath),
            fallbackLabel = "$label unavailable",
            targetIdentity = MediaArtTargetIdentity(
                surfaceKey = surfaceKey,
                itemKey = itemKey,
                semanticLabel = label,
            ),
            grounding = grounding,
        )
        return DetailPageArt(
            role = key.category.toDetailArtRole(),
            label = label,
            mediaArt = mediaArt,
            imageState = imageStateFor(mediaArt, imageResolutions[key]),
        )
    }

    private fun noArt(label: String, reason: String): DetailPageArt = DetailPageArt(
        role = DetailArtRole.None,
        label = label,
        mediaArt = null,
        imageState = DetailImageState.NoArt(label = "missing", reason = reason),
    )

    private fun imageStateFor(
        art: MediaArtObject,
        resolution: ImageResolution?,
    ): DetailImageState = when (resolution) {
        is ImageResolution.Ready -> DetailImageState.Ready(
            label = resolution.label,
            staleOffline = resolution.stale,
            offlineMessage = resolution.offlineMessage,
        )
        is ImageResolution.Pending -> DetailImageState.Pending(
            label = resolution.label,
            staleOffline = resolution.stale,
            retryAfterMillis = resolution.retryAfterMillis,
            message = "Image pending. Retry after ${resolution.retryAfterMillis} ms.",
        )
        is ImageResolution.Failed -> DetailImageState.Failed(
            label = resolution.label,
            staleOffline = resolution.stale,
            reason = resolution.reason,
            retryable = resolution.retryable,
        )
        is ImageResolution.Placeholder -> DetailImageState.NoArt(
            label = resolution.label,
            reason = resolution.reason,
        )
        null -> DetailImageState.Pending(
            label = "queued",
            staleOffline = false,
            message = "${art.fallbackLabel} while manifest lookup is queued.",
        )
    }

    private fun seasonsRail(
        stableKey: String,
        route: MediaRouteArgs,
        seasons: List<SeasonDetail>,
        seriesStatus: WatchSeriesStatus?,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRail {
        if (seasons.isEmpty()) {
            return DetailRail(
                stableKey = stableKey,
                kind = DetailRailKind.Seasons,
                title = "Seasons",
                state = DetailRailState.Empty,
                cardKind = DetailRailCardKind.Poster,
                activationPolicy = DetailRailActivationPolicy.Navigate,
                items = emptyList(),
                emptyMessage = "No seasons are cached for this series bundle yet.",
            )
        }
        return DetailRail(
            stableKey = stableKey,
            kind = DetailRailKind.Seasons,
            title = "Seasons",
            state = DetailRailState.Available,
            cardKind = DetailRailCardKind.Poster,
            activationPolicy = DetailRailActivationPolicy.Navigate,
            items = seasons.sortedBy { com.ferrex.presentation.ffi.seasonOrder(it.seasonNumber.toUInt()) }.map { season ->
                val status = seriesStatus?.seasons?.get(season.seasonNumber)
                DetailRailItem(
                    stableId = season.id,
                    title = com.ferrex.presentation.ffi.seasonLabel(season.seasonNumber.toUInt()),
                    subtitle = seasonSubtitle(season, status),
                    badge = status?.let { com.ferrex.presentation.ffi.watchBadge(it.watched.toUInt(), it.total.toUInt(), it.inProgress.toUInt()) },
                    progress = status?.let { if (it.total > 0) it.watched.toFloat() / it.total.toFloat() else 0f },
                    watchedOf = status?.takeIf { it.total > 0 }?.let { it.watched to it.total },
                    art = artFor(
                        key = seasonArtKey(season),
                        fallbackPath = season.images.posterFallbackPath,
                        label = "${season.title} poster",
                        surfaceKey = stableKey,
                        itemKey = season.id,
                        imageResolutions = imageResolutions,
                    ),
                    route = MediaRouteArgs(
                        mediaType = BrowseMediaType.Season,
                        mediaId = season.id,
                        libraryId = route.libraryId,
                        sourceSurface = route.sourceSurface,
                        seriesId = route.seriesId ?: route.mediaId,
                        selectedSeasonId = season.id,
                    ),
                )
            },
        )
    }

    private fun episodesRail(
        stableKey: String,
        title: String,
        route: MediaRouteArgs,
        episodes: List<EpisodeDetail>,
        availability: EpisodesAvailability,
        watchState: WatchRepositoryState,
        seriesStatus: WatchSeriesStatus?,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRail {
        if (availability is EpisodesAvailability.Unavailable) {
            return DetailRail(
                stableKey = stableKey,
                kind = DetailRailKind.Episodes,
                title = title,
                state = DetailRailState.Unavailable,
                cardKind = DetailRailCardKind.Still,
                activationPolicy = DetailRailActivationPolicy.Play,
                items = emptyList(),
                unavailableMessage = availability.message,
            )
        }
        if (episodes.isEmpty()) {
            return DetailRail(
                stableKey = stableKey,
                kind = DetailRailKind.Episodes,
                title = title,
                state = DetailRailState.Empty,
                cardKind = DetailRailCardKind.Still,
                activationPolicy = DetailRailActivationPolicy.Play,
                items = emptyList(),
                emptyMessage = "No episodes are cached for this detail surface.",
            )
        }
        return DetailRail(
            stableKey = stableKey,
            kind = DetailRailKind.Episodes,
            title = title,
            state = DetailRailState.Available,
            cardKind = DetailRailCardKind.Still,
            activationPolicy = DetailRailActivationPolicy.Play,
            items = episodes.map { episode ->
                episodeRailItem(stableKey, route, episode, watchState, seriesStatus, imageResolutions)
            },
        )
    }

    private fun siblingEpisodesRail(
        stableKey: String,
        currentEpisode: EpisodeDetail,
        route: MediaRouteArgs,
        siblings: List<EpisodeDetail>,
        watchState: WatchRepositoryState,
        seriesStatus: WatchSeriesStatus?,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRail {
        val seasonSiblings = seasonSiblings(currentEpisode, siblings)
        if (seasonSiblings.isEmpty()) {
            return DetailRail(
                stableKey = stableKey,
                kind = DetailRailKind.SiblingEpisodes,
                title = "More from Season ${currentEpisode.seasonNumber}",
                state = DetailRailState.Unavailable,
                cardKind = DetailRailCardKind.Still,
                activationPolicy = DetailRailActivationPolicy.Play,
                items = emptyList(),
                unavailableMessage = "Sibling episode data is unavailable in the cached series bundle.",
            )
        }
        return DetailRail(
            stableKey = stableKey,
            kind = DetailRailKind.SiblingEpisodes,
            title = "More from Season ${currentEpisode.seasonNumber}",
            state = DetailRailState.Available,
            cardKind = DetailRailCardKind.Still,
            activationPolicy = DetailRailActivationPolicy.Play,
            items = seasonSiblings.map { episode ->
                episodeRailItem(stableKey, route, episode, watchState, seriesStatus, imageResolutions).copy(selected = episode.id == currentEpisode.id)
            },
        )
    }

    private fun episodeRailItem(
        stableKey: String,
        sourceRoute: MediaRouteArgs,
        episode: EpisodeDetail,
        watchState: WatchRepositoryState,
        seriesStatus: WatchSeriesStatus?,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRailItem {
        val progress = watchState.mediaProgress(episode.id)
        val episodeStatus = seriesStatus?.episodeStatus(episode.seasonNumber, episode.episodeNumber)
        val ratio = progress?.progressRatio ?: episodeStatus?.progress
        val watched = progress?.isCompleted ?: (episodeStatus?.state == WatchEpisodeState.Completed)
        val route = MediaRouteArgs(
            mediaType = BrowseMediaType.Episode,
            mediaId = episode.id,
            libraryId = episode.libraryId,
            sourceSurface = sourceRoute.sourceSurface,
            seriesId = episode.seriesId,
            selectedSeasonId = episode.seasonId,
            selectedEpisodeId = episode.id,
            replaceEpisode = stableKey.contains(":siblings"),
        )
        return DetailRailItem(
            stableId = episode.id,
            title = "S${episode.seasonNumber} E${episode.episodeNumber}: ${episode.title}",
            shortTitle = "${episode.episodeNumber}. ${episode.title}",
            runtimeMinutes = episode.runtimeMinutes,
            subtitle = episode.overview ?: episode.airDate,
            badge = com.ferrex.presentation.ffi.watchBadge(if (watched) 1u else 0u, 1u, if (ratio != null && ratio > 0f && !watched) 1u else 0u),
            progress = ratio,
            art = artFor(
                key = episodeArtKey(episode),
                fallbackPath = episode.images.stillFallbackPath ?: episode.images.posterFallbackPath,
                label = "${episode.title} still",
                surfaceKey = stableKey,
                itemKey = episode.id,
                imageResolutions = imageResolutions,
            ),
            route = route,
            playLabel = com.ferrex.presentation.ffi.episodePlayLabel(progress?.hasResumePosition == true, episode.seasonNumber.toUInt(),
                episode.episodeNumber.toUInt(), progress?.positionSeconds?.let { (it * 1000).toLong().toULong() }),
            playbackContract = DetailRouteContracts.episodeResume(episode, progress, sourceRoute)
                ?: DetailRouteContracts.episodeStartOver(episode, sourceRoute),
        )
    }

    private fun castRail(
        stableKey: String,
        title: String,
        kind: DetailRailKind,
        cast: List<DetailCastCredit>,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRail {
        if (cast.isEmpty()) {
            return DetailRail(
                stableKey = stableKey,
                kind = kind,
                title = title,
                state = DetailRailState.Unavailable,
                cardKind = DetailRailCardKind.Profile,
                activationPolicy = DetailRailActivationPolicy.Disabled,
                items = emptyList(),
                unavailableMessage = "$title/profile data is unavailable in this cached detail contract.",
            )
        }
        return DetailRail(
            stableKey = stableKey,
            kind = kind,
            title = title,
            state = DetailRailState.Available,
            cardKind = DetailRailCardKind.Profile,
            activationPolicy = DetailRailActivationPolicy.Disabled,
            items = cast.map { credit ->
                DetailRailItem(
                    stableId = credit.personId ?: credit.personTmdbId?.toString() ?: credit.creditId ?: credit.name,
                    title = credit.name,
                    personTmdbId = credit.personTmdbId?.takeIf { it > 0 },
                    subtitle = credit.character,
                    badge = credit.knownForDepartment,
                    progress = null,
                    art = artFor(
                        key = profileKey(credit),
                        fallbackPath = credit.profileImages.profileFallbackPath,
                        label = "${credit.name} profile",
                        surfaceKey = stableKey,
                        itemKey = credit.personId ?: credit.personTmdbId?.toString() ?: credit.name,
                        imageResolutions = imageResolutions,
                    ),
                )
            },
        )
    }

    private fun guestCastRail(
        stableKey: String,
        guestStars: List<Pair<EpisodeDetail, DetailCastCredit>>,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRail {
        if (guestStars.isEmpty()) {
            return DetailRail(
                stableKey = stableKey,
                kind = DetailRailKind.GuestCast,
                title = "Episode guests",
                state = DetailRailState.Unavailable,
                cardKind = DetailRailCardKind.Profile,
                activationPolicy = DetailRailActivationPolicy.Disabled,
                items = emptyList(),
                unavailableMessage = "Episode guest/profile data is unavailable in this cached detail contract.",
            )
        }
        return DetailRail(
            stableKey = stableKey,
            kind = DetailRailKind.GuestCast,
            title = "Episode guests",
            state = DetailRailState.Available,
            cardKind = DetailRailCardKind.Profile,
            activationPolicy = DetailRailActivationPolicy.Disabled,
            items = guestStars.map { (episode, credit) ->
                DetailRailItem(
                    stableId = listOfNotNull(episode.id, credit.personId ?: credit.personTmdbId?.toString() ?: credit.name).joinToString(":"),
                    title = credit.name,
                    personTmdbId = credit.personTmdbId?.takeIf { it > 0 },
                    subtitle = listOfNotNull(credit.character, "S${episode.seasonNumber} E${episode.episodeNumber}").joinToString(" • "),
                    badge = credit.knownForDepartment,
                    progress = null,
                    art = artFor(
                        key = profileKey(credit),
                        fallbackPath = credit.profileImages.profileFallbackPath,
                        label = "${credit.name} profile",
                        surfaceKey = stableKey,
                        itemKey = "${episode.id}:${credit.personId ?: credit.personTmdbId?.toString() ?: credit.name}",
                        imageResolutions = imageResolutions,
                    ),
                )
            },
        )
    }

    private fun crewRail(
        stableKey: String,
        crew: List<DetailCrewCredit>,
        imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRail {
        if (crew.isEmpty()) {
            return DetailRail(
                stableKey = stableKey,
                kind = DetailRailKind.Crew,
                title = "Crew",
                state = DetailRailState.Unavailable,
                cardKind = DetailRailCardKind.Profile,
                activationPolicy = DetailRailActivationPolicy.Disabled,
                items = emptyList(),
                unavailableMessage = "Crew/profile data is unavailable in this cached detail contract.",
            )
        }
        return DetailRail(
            stableKey = stableKey,
            kind = DetailRailKind.Crew,
            title = "Crew",
            state = DetailRailState.Available,
            cardKind = DetailRailCardKind.Profile,
            activationPolicy = DetailRailActivationPolicy.Disabled,
            items = crew.map { credit ->
                DetailRailItem(
                    stableId = credit.personId ?: credit.personTmdbId?.toString() ?: credit.creditId ?: "${credit.department}:${credit.name}",
                    title = credit.name,
                    personTmdbId = credit.personTmdbId?.takeIf { it > 0 },
                    subtitle = credit.job,
                    badge = credit.department,
                    progress = null,
                    art = artFor(
                        key = profileKey(credit),
                        fallbackPath = credit.profileImages.profileFallbackPath,
                        label = "${credit.name} profile",
                        surfaceKey = stableKey,
                        itemKey = credit.personId ?: credit.personTmdbId?.toString() ?: credit.name,
                        imageResolutions = imageResolutions,
                    ),
                )
            },
        )
    }

    private fun relatedRail(
        stableKey: String,
        title: String,
        kind: DetailRailKind,
        refs: List<DetailRelatedMediaRef>,
        @Suppress("UNUSED_PARAMETER") imageResolutions: Map<ImageRequestKey, ImageResolution>,
    ): DetailRail {
        if (refs.isEmpty()) {
            return DetailRail(
                stableKey = stableKey,
                kind = kind,
                title = title,
                state = DetailRailState.Unavailable,
                cardKind = DetailRailCardKind.Text,
                activationPolicy = DetailRailActivationPolicy.Disabled,
                items = emptyList(),
                unavailableMessage = "$title data is unavailable in this cached detail contract.",
            )
        }
        return DetailRail(
            stableKey = stableKey,
            kind = kind,
            title = title,
            state = DetailRailState.Available,
            cardKind = DetailRailCardKind.Text,
            activationPolicy = DetailRailActivationPolicy.Disabled,
            items = refs.map { ref ->
                val label = ref.title ?: ref.tmdbId?.let { "TMDB $it" } ?: "Untitled related title"
                DetailRailItem(
                    stableId = ref.tmdbId?.toString() ?: label,
                    title = label,
                    subtitle = ref.tmdbId?.let { "TMDB $it" },
                    badge = null,
                    progress = null,
                    art = noArt("$label artwork", "Related-media refs do not include visible artwork yet."),
                )
            },
        )
    }

    private fun movieMetadata(movie: MovieDetail, progress: WatchMediaProgress?): List<DetailMetadataItem> = buildList {
        movie.releaseDate?.take(4)?.let { add(DetailMetadataItem(it)) }
        movie.runtimeMinutes?.let { add(DetailMetadataItem("$it min")) }
        movie.contentRating?.let { add(DetailMetadataItem(it)) }
        movie.voteAverage?.let { add(DetailMetadataItem("★ ${"%.1f".format(it)}", DetailTone.Warning, DetailMetadataKind.AudienceRating)) }
        progress?.let { add(mediaWatchMetadata(it)) }
    }

    private fun movieFacts(movie: MovieDetail): List<DetailFactItem> = buildList {
        movie.status?.let { add(DetailFactItem("Status", it)) }
        movie.releaseDate?.let { add(DetailFactItem("Release date", it)) }
        movie.fileName?.let { add(DetailFactItem("Target file", it, DetailTone.Muted)) }
        movie.tmdbId?.let { add(DetailFactItem("TMDB", it.toString(), DetailTone.Muted)) }
    }

    private fun counted(count: Int, noun: String): String = if (count == 1) "1 $noun" else "$count ${noun}s"

    private fun seriesMetadata(series: SeriesDetail, status: WatchSeriesStatus?): List<DetailMetadataItem> = buildList {
        series.firstAirDate?.take(4)?.let { add(DetailMetadataItem(it)) }
        (series.availableSeasons ?: series.numberOfSeasons)?.let { add(DetailMetadataItem(counted(it, "season"))) }
        (series.availableEpisodes ?: series.numberOfEpisodes)?.let { add(DetailMetadataItem(counted(it, "episode"))) }
        series.contentRating?.let { add(DetailMetadataItem(it)) }
        series.voteAverage?.let { add(DetailMetadataItem("★ ${"%.1f".format(it)}", DetailTone.Warning, DetailMetadataKind.AudienceRating)) }
        status?.let { add(seriesWatchMetadata(it)) }
    }

    private fun seriesFacts(series: SeriesDetail): List<DetailFactItem> = buildList {
        series.status?.let { add(DetailFactItem("Status", it)) }
        series.firstAirDate?.let { add(DetailFactItem("First air date", it)) }
        series.lastAirDate?.let { add(DetailFactItem("Last air date", it)) }
        add(DetailFactItem("Production", if (series.inProduction) "In production" else "Ended", DetailTone.Muted))
        series.tmdbId?.let { add(DetailFactItem("TMDB", it.toString(), DetailTone.Muted)) }
    }

    private fun seasonMetadata(season: SeasonDetail, status: WatchSeasonStatus?): List<DetailMetadataItem> = buildList {
        season.airDate?.take(4)?.let { add(DetailMetadataItem(it)) }
        season.episodeCount?.let { add(DetailMetadataItem(counted(it, "episode"))) }
        season.runtimeMinutes?.let { add(DetailMetadataItem("$it min")) }
        status?.let { add(DetailMetadataItem(seasonBadge(it), if (it.isCompleted) DetailTone.Success else DetailTone.Accent, DetailMetadataKind.WatchState)) }
    }

    private fun seasonFacts(season: SeasonDetail): List<DetailFactItem> = buildList {
        add(DetailFactItem("Season", season.seasonNumber.toString()))
        season.airDate?.let { add(DetailFactItem("Air date", it)) }
        season.episodeCount?.let { add(DetailFactItem("Episodes", it.toString())) }
    }

    private fun episodeMetadata(
        episode: EpisodeDetail,
        progress: WatchMediaProgress?,
        status: WatchEpisodeStatus?,
    ): List<DetailMetadataItem> = buildList {
        episode.airDate?.take(4)?.let { add(DetailMetadataItem(it)) }
        episode.runtimeMinutes?.let { add(DetailMetadataItem("$it min")) }
        add(DetailMetadataItem("Season ${episode.seasonNumber}"))
        add(DetailMetadataItem("Episode ${episode.episodeNumber}"))
        progress?.let { add(mediaWatchMetadata(it)) } ?: status?.let { add(episodeWatchMetadata(it)) }
    }

    private fun episodeFacts(episode: EpisodeDetail): List<DetailFactItem> = buildList {
        add(DetailFactItem("Episode key", episode.episodeKey))
        episode.airDate?.let { add(DetailFactItem("Air date", it)) }
        episode.fileName?.let { add(DetailFactItem("Target file", it, DetailTone.Muted)) }
        episode.tmdbSeriesId?.let { add(DetailFactItem("TMDB series", it.toString(), DetailTone.Muted)) }
    }

    /**
     * A movie's or episode's watch summary. With a progress record, its state and message are
     * Rust's item note (D5, D9, D16), so the summary never offers a resume the actions do not.
     */
    private fun mediaWatchState(
        scopeKey: String,
        label: String,
        progress: WatchMediaProgress?,
        note: ItemNote?,
        lastError: String? = null,
    ): DetailWatchState = when {
        progress == null || note == null -> DetailWatchState(
            scopeKey = scopeKey,
            label = label,
            state = DetailWatchStateKind.Unknown,
            progress = 0f,
            pendingMutation = false,
            message = watchRefreshMessage(
                lastError = lastError,
                fallback = "Watch state has not loaded yet. Retry watch state keeps this detail recoverable.",
            ),
        )
        else -> DetailWatchState(
            scopeKey = scopeKey,
            label = label,
            state = when (note.watch) {
                EpisodeWatch.COMPLETED -> DetailWatchStateKind.Watched
                EpisodeWatch.IN_PROGRESS -> DetailWatchStateKind.InProgress
                EpisodeWatch.UNWATCHED -> DetailWatchStateKind.Unwatched
            },
            progress = when (note.watch) {
                EpisodeWatch.COMPLETED -> 1f
                EpisodeWatch.IN_PROGRESS -> progress.progressRatio
                EpisodeWatch.UNWATCHED -> 0f
            },
            pendingMutation = progress.pendingMutation,
            message = note.copy.en,
        )
    }

    private fun seriesWatchState(
        series: SeriesDetail,
        status: WatchSeriesStatus?,
        lastError: String? = null,
    ): DetailWatchState = when {
        series.tmdbId == null -> DetailWatchState(
            scopeKey = series.id,
            label = "Series watch state",
            state = DetailWatchStateKind.Unavailable,
            progress = 0f,
            pendingMutation = false,
            message = "Series watch state requires a TMDB series id.",
        )
        status == null -> DetailWatchState(
            scopeKey = series.tmdbId.toString(),
            label = "Series watch state",
            state = DetailWatchStateKind.Unknown,
            progress = 0f,
            pendingMutation = false,
            message = watchRefreshMessage(
                lastError = lastError,
                fallback = "Retry to load series watch state and next episode.",
            ),
        )
        status.isCompleted -> DetailWatchState(
            scopeKey = series.tmdbId.toString(),
            label = "Series watch state",
            state = DetailWatchStateKind.Watched,
            progress = 1f,
            pendingMutation = status.pendingMutation,
            message = "${status.watched} of ${status.totalEpisodes} watched.",
        )
        status.inProgress > 0 || status.watched > 0 -> DetailWatchState(
            scopeKey = series.tmdbId.toString(),
            label = "Series watch state",
            state = DetailWatchStateKind.InProgress,
            progress = status.progressRatio,
            pendingMutation = status.pendingMutation,
            message = "${status.watched} of ${status.totalEpisodes} watched; ${status.inProgress} in progress.",
        )
        else -> DetailWatchState(
            scopeKey = series.tmdbId.toString(),
            label = "Series watch state",
            state = DetailWatchStateKind.Unwatched,
            progress = 0f,
            pendingMutation = status.pendingMutation,
            message = "No episodes watched yet.",
        )
    }

    private fun seasonWatchState(
        season: SeasonDetail,
        status: WatchSeasonStatus?,
        tmdbSeriesId: Long?,
        lastError: String? = null,
    ): DetailWatchState? = when {
        status != null -> DetailWatchState(
            scopeKey = "season:${season.id}",
            label = "Season watch state",
            state = when {
                status.isCompleted -> DetailWatchStateKind.Watched
                status.watched > 0 || status.inProgress > 0 -> DetailWatchStateKind.InProgress
                else -> DetailWatchStateKind.Unwatched
            },
            progress = if (status.total > 0) (status.watched.toFloat() / status.total.toFloat()).coerceIn(0f, 1f) else 0f,
            pendingMutation = false,
            message = "${status.watched} of ${status.total} watched; ${status.inProgress} in progress.",
        )
        tmdbSeriesId != null || !lastError.isNullOrBlank() -> DetailWatchState(
            scopeKey = "season:${season.id}",
            label = "Season watch state",
            state = DetailWatchStateKind.Unknown,
            progress = 0f,
            pendingMutation = false,
            message = watchRefreshMessage(
                lastError = lastError,
                fallback = "Retry to load season watch state.",
            ),
        )
        else -> null
    }

    private fun episodeWatchState(
        episode: EpisodeDetail,
        progress: WatchMediaProgress?,
        status: WatchEpisodeStatus?,
        note: ItemNote?,
        lastError: String? = null,
    ): DetailWatchState {
        val mediaState = mediaWatchState(episode.id, "Episode watch state", progress, note, lastError)
        if (progress != null || status == null) return mediaState
        return DetailWatchState(
            scopeKey = episode.id,
            label = "Episode watch state",
            state = when (status.state) {
                WatchEpisodeState.Completed -> DetailWatchStateKind.Watched
                WatchEpisodeState.InProgress -> DetailWatchStateKind.InProgress
                WatchEpisodeState.Unwatched -> DetailWatchStateKind.Unwatched
            },
            progress = status.progress,
            pendingMutation = false,
            message = when (status.state) {
                WatchEpisodeState.Completed -> "Completed according to series watch state."
                WatchEpisodeState.InProgress -> "In progress according to series watch state."
                WatchEpisodeState.Unwatched -> "Unwatched according to series watch state."
            },
        )
    }

    private fun watchRefreshMessage(lastError: String?, fallback: String): String =
        if (lastError.isNullOrBlank()) fallback else "Watch progress unavailable."

    private fun mediaWatchMetadata(progress: WatchMediaProgress): DetailMetadataItem = when {
        progress.isCompleted -> DetailMetadataItem("Watched", DetailTone.Success, DetailMetadataKind.WatchState)
        progress.progressRatio > 0f -> DetailMetadataItem("${detailProgressPercent(progress.progressRatio)} watched", DetailTone.Accent, DetailMetadataKind.WatchState)
        else -> DetailMetadataItem("Unwatched", DetailTone.Muted, DetailMetadataKind.WatchState)
    }

    private fun seriesWatchMetadata(status: WatchSeriesStatus): DetailMetadataItem = when {
        status.isCompleted -> DetailMetadataItem("Watched", DetailTone.Success, DetailMetadataKind.WatchState)
        status.inProgress > 0 -> DetailMetadataItem("${status.watched}/${status.totalEpisodes} watched · ${status.inProgress} in progress", DetailTone.Accent, DetailMetadataKind.WatchState)
        status.watched > 0 -> DetailMetadataItem("${status.watched}/${status.totalEpisodes} watched", DetailTone.Accent, DetailMetadataKind.WatchState)
        else -> DetailMetadataItem("Unwatched", DetailTone.Muted, DetailMetadataKind.WatchState)
    }

    private fun episodeWatchMetadata(status: WatchEpisodeStatus): DetailMetadataItem = when (status.state) {
        WatchEpisodeState.Completed -> DetailMetadataItem("Watched", DetailTone.Success, DetailMetadataKind.WatchState)
        WatchEpisodeState.InProgress -> DetailMetadataItem(if (status.progress > 0f) "${detailProgressPercent(status.progress)} watched" else "In progress", DetailTone.Accent, DetailMetadataKind.WatchState)
        WatchEpisodeState.Unwatched -> DetailMetadataItem("Unwatched", DetailTone.Muted, DetailMetadataKind.WatchState)
    }

    private fun seasonSubtitle(season: SeasonDetail, status: WatchSeasonStatus?): String = buildList {
        (season.episodeCount ?: status?.total)?.let { add(counted(it, "episode")) }
        season.airDate?.take(4)?.let { add(it) }
        season.runtimeMinutes?.let { add("$it min") }
    }.joinToString(" • ").ifBlank { "Season ${season.seasonNumber}" }

    private fun seasonBadge(status: WatchSeasonStatus): String = when {
        status.isCompleted -> "Watched"
        status.inProgress > 0 -> "${status.inProgress} in progress"
        status.watched > 0 -> "${status.watched}/${status.total} watched"
        else -> "Unwatched"
    }

    private fun DetailImageSet.fallbackPathFor(key: ImageRequestKey?): String? = when (key) {
        backdrop -> backdropFallbackPath
        poster -> posterFallbackPath
        still -> stillFallbackPath
        else -> null
    }

    private fun BrowseImageCategory.toDetailArtRole(): DetailArtRole = when (this) {
        BrowseImageCategory.Poster -> DetailArtRole.Poster
        BrowseImageCategory.Backdrop -> DetailArtRole.Backdrop
        BrowseImageCategory.Profile -> DetailArtRole.Profile
        BrowseImageCategory.Episode -> DetailArtRole.Still
    }

}

/** Shared detail copy only: never infer a position or a positive ratio from an activity badge. */
internal fun detailProgressPercent(ratio: Float): String = if (ratio > 0f && ratio < 0.01f) "<1%"
    else "${(ratio * 100f).toInt().coerceIn(0, 100)}%"

/** A peer's current capability controls fresh aggregate actions; playback facts stay unchanged. */
internal fun DetailPageModel.withBulkWatchAvailability(supported: Boolean): DetailPageModel {
    fun gate(action: DetailPageAction): DetailPageAction =
        if (!supported && action.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched) &&
            (kind in setOf(DetailPageKind.Series, DetailPageKind.Season) || action.bulkScope != null))
            action.copy(enabled=false,disabledReason="Bulk watch actions aren’t available on this server.") else action
    return copy(actions=actions.map(::gate),seasonSelector=seasonSelector?.let { it.copy(actions=it.actions.map(::gate)) })
}
