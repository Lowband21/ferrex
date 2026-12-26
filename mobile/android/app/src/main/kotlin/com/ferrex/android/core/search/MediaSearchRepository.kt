package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.messageOrFallback
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.BrowseImageCategory
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.withContext
import kotlinx.coroutines.NonCancellable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.intOrNull
import com.ferrex.android.core.library.CachedMediaLookupKey
import com.ferrex.android.core.library.CachedMediaReference
import com.ferrex.android.core.library.CachedMediaResyncSummary
import com.ferrex.android.core.library.CachedMediaType
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope

interface MediaSearchCache {
    fun resolve(scope: ServerCacheScope, id: SearchMediaId): CachedMediaReference?
    fun freshness(scope: ServerCacheScope): LibraryFreshness
    suspend fun resync(scope: ServerCacheScope, id: SearchMediaId): CachedMediaResyncSummary
}

class MediaSearchRepository(
    private val transport: MediaSearchTransport,
    private val cache: MediaSearchCache,
) {
    internal val connections = ConnectionReader(transport)
    internal var discoveryReviewStore: DiscoveryReviewStore? = null
    internal fun reviewController(jobs: kotlinx.coroutines.CoroutineScope, current: (PhoneSearchBinding) -> Boolean) =
        discoveryReviewStore?.let { DiscoveryReviewController(jobs, transport, it, current) }

    /** Only explicit Discover actions call this; typing and Search remain deterministic. */
    suspend fun discover(scope: ServerCacheScope, text: String, filters: SearchMediaFilters = SearchMediaFilters()): MediaSearchOutcome {
        val query = text.trim()
        if (query.isEmpty()) return MediaSearchOutcome.Idle
        if (!ContentAccessAuthority.isCurrent(scope)) return authorityFailure(query)
        val hardFilters = try { filters.toDiscoveryFilters() } catch (error: IllegalArgumentException) {
            return MediaSearchOutcome.Failure(query, SearchFailureKind.InvalidResponse, error.message ?: "Discovery cannot preserve these filters. Use Search.", false)
        }
        var proposalId: String? = null
        var terminal = false
        try {
            return withTimeoutOrNull(190_000L) {
                val started = transport.startDiscovery(DiscoveryRequest(prompt = query, pipeline = DiscoveryPipelineOptions(), libraryIds = filters.libraryIds, filters = hardFilters))
                if (started is ApiResult.Success) proposalId = started.data.proposalId
                currentCoroutineContext().ensureActive()
                if (!acceptResponse(scope, started)) return@withTimeoutOrNull authorityFailure(query)
                if (started !is ApiResult.Success) return@withTimeoutOrNull started.toFailure(query)
                proposalId = started.data.proposalId
                while (true) {
                    delay(500L)
                    if (!ContentAccessAuthority.isCurrent(scope)) return@withTimeoutOrNull authorityFailure(query)
                    val result = transport.readDiscovery(started.data.proposalId)
                    currentCoroutineContext().ensureActive()
                    if (!acceptResponse(scope, result)) return@withTimeoutOrNull authorityFailure(query)
                    if (result !is ApiResult.Success) return@withTimeoutOrNull result.toFailure(query)
                    when (result.data.status) {
                        "queued", "running" -> continue
                        "succeeded" -> {
                            terminal = true
                            val proposal = result.data.proposal ?: return@withTimeoutOrNull MediaSearchOutcome.Failure(query, SearchFailureKind.InvalidResponse, "Discovery finished without a proposal. Retry explicitly.", true)
                            if (proposal.choices.any { it.card == null || it.card.mediaId != it.mediaId }) return@withTimeoutOrNull MediaSearchOutcome.Failure(query, SearchFailureKind.InvalidResponse, "Discovery returned incomplete cards. Retry explicitly.", true)
                            if (proposal.choices.any { !ContentAccessAuthority.permits(scope, it.card!!.libraryId) }) return@withTimeoutOrNull authorityFailure(query)
                            return@withTimeoutOrNull proposal.searchOutcome(query)
                        }
                        "failed", "cancelled" -> { terminal = true; return@withTimeoutOrNull MediaSearchOutcome.Failure(query, SearchFailureKind.Server, result.data.error ?: "Discovery did not produce a proposal. Retry explicitly.", true) }
                        else -> return@withTimeoutOrNull MediaSearchOutcome.Failure(query, SearchFailureKind.InvalidResponse, "Unknown Discovery state", true)
                    }
                }
                @Suppress("UNREACHABLE_CODE") MediaSearchOutcome.Idle
            } ?: MediaSearchOutcome.Failure(query, SearchFailureKind.Server, "Discovery reached its deadline. Retry explicitly.", true)
        } finally {
            val id = proposalId
            if (!terminal && id != null) withContext(NonCancellable) { withTimeoutOrNull(2_000L) { transport.cancelDiscovery(id) } }
        }
    }

    suspend fun search(
        scope: ServerCacheScope,
        text: String,
        limit: Int = SearchLimits.DEFAULT,
        cursor: String? = null,
        filters: SearchMediaFilters = SearchMediaFilters(),
    ): MediaSearchOutcome {
        val query = text.trim()
        if (query.isEmpty()) return MediaSearchOutcome.Idle
        if (!ContentAccessAuthority.isCurrent(scope)) return authorityFailure(query)

        if (transport.supportsGlobalSearch) {
            val response = transport.globalSearch(GlobalSearchRequest(query, filters = filters, pageSize = SearchLimits.normalize(limit), cursor = cursor,
                groupType = filters.groupType?.mediaType))
            // A cancelled A-B-A or account/server effect may not publish any outcome.
            currentCoroutineContext().ensureActive()
            if (!acceptResponse(scope, response)) return authorityFailure(query)
            return when (response) {
                is ApiResult.Success -> {
                    val grant = ContentAccessAuthority.snapshot(scope) ?: return authorityFailure(query)
                    if (response.data.policyRevision != grant.policyRevision) {
                        if (response.data.policyRevision > grant.policyRevision) ContentAccessAuthority.stale(scope)
                        return authorityFailure(query)
                    }
                    if (response.data.groups.any { group ->
                        !ContentAccessAuthority.permits(scope, group.card.libraryId) ||
                            group.episodes.any { !ContentAccessAuthority.permits(scope, it.card.libraryId) }
                    }) return authorityFailure(query)
                    val requestedGroup = filters.groupType?.mediaType
                    if (requestedGroup != null && (response.data.groupType != requestedGroup || response.data.groups.any { group ->
                        group.card.mediaId.type.routeSegment != requestedGroup ||
                            group.episodes.any { requestedGroup != "series" || it.card.mediaId.type != SearchMediaType.Episode }
                    })) return resultScopeFailure(query)
                    if (filters.libraryIds.isNotEmpty() && response.data.groups.any { group ->
                        group.card.libraryId !in filters.libraryIds || group.episodes.any { it.card.libraryId !in filters.libraryIds }
                    }) return resultScopeFailure(query)
                    if (response.data.groups.isEmpty()) MediaSearchOutcome.NoResults(query)
                    else MediaSearchOutcome.Results(query, response.data.groups.flatMap { group ->
                        val section = group.resultSection()
                        listOf(group.card.toSearchRow(group.id, false, group.primaryMatch, group.totalMatchingEpisodes, section)) +
                            group.episodes.map { episode -> episode.card.toSearchRow(group.id, true, episode.matched, 0, section) }
                    }, staleCache = false, nextCursor = response.data.nextCursor, totalGroups = response.data.totalGroups)
                }
                else -> response.toFailure(query)
            }
        }
        if (filters.groupType != null) return resultScopeFailure(query)
        val response = transport.queryMedia(query, SearchLimits.normalize(limit))
        currentCoroutineContext().ensureActive()
        if (!acceptResponse(scope, response)) return authorityFailure(query)
        return when (response) {
            is ApiResult.Success -> resolveHits(scope, query, response.data)
            is ApiResult.HttpError -> MediaSearchOutcome.Failure(
                query = query,
                kind = SearchFailureKind.Http,
                message = "Server returned ${response.code}: ${response.message}",
                retryable = response.code == 408 || response.code == 409 || response.code == 425 || response.code == 429 || response.code >= 500,
            )
            is ApiResult.NetworkError -> MediaSearchOutcome.Failure(
                query = query,
                kind = SearchFailureKind.NetworkOffline,
                message = response.message.ifBlank { "Network unavailable" },
                retryable = true,
            )
            is ApiResult.ServerError -> MediaSearchOutcome.Failure(
                query = query,
                kind = SearchFailureKind.Server,
                message = response.message,
                retryable = true,
            )
            ApiResult.EmptyBody -> MediaSearchOutcome.Failure(
                query = query,
                kind = SearchFailureKind.InvalidResponse,
                message = "Server returned an empty search response",
                retryable = true,
            )
            is ApiResult.ParseError -> MediaSearchOutcome.Failure(
                query = query,
                kind = SearchFailureKind.InvalidResponse,
                message = response.messageOrFallback("Search response was not understood"),
                retryable = true,
            )
        }
    }

    private fun authorityFailure(query: String) = MediaSearchOutcome.Failure(
        query, SearchFailureKind.InvalidResponse, "Content access changed. Reconnect before searching again.", false,
    )

    private fun resultScopeFailure(query: String) = MediaSearchOutcome.Failure(
        query, SearchFailureKind.InvalidResponse, "The server could not preserve the selected result type or library filter. Update the server and search again.", false,
    )

    private fun acceptResponse(scope: ServerCacheScope, response: ApiResult<*>): Boolean {
        if (response is ApiResult.HttpError && response.code == 403) ContentAccessAuthority.stale(scope)
        return ContentAccessAuthority.isCurrent(scope)
    }


    private fun ApiResult<*>.toFailure(query: String): MediaSearchOutcome.Failure = when (this) {
        is ApiResult.HttpError -> MediaSearchOutcome.Failure(query, SearchFailureKind.Http, "Server returned $code: $message", code == 408 || code == 409 || code == 425 || code == 429 || code >= 500)
        is ApiResult.NetworkError -> MediaSearchOutcome.Failure(query, SearchFailureKind.NetworkOffline, message.ifBlank { "Network unavailable" }, true)
        is ApiResult.ServerError -> MediaSearchOutcome.Failure(query, SearchFailureKind.Server, message, true)
        ApiResult.EmptyBody -> MediaSearchOutcome.Failure(query, SearchFailureKind.InvalidResponse, "Server returned an empty search response", true)
        is ApiResult.ParseError -> MediaSearchOutcome.Failure(query, SearchFailureKind.InvalidResponse, messageOrFallback("Search response was not understood"), true)
        is ApiResult.Success -> error("A successful response must be handled before failure conversion")
    }

    private suspend fun resolveHits(
        scope: ServerCacheScope,
        query: String,
        hits: List<SearchMediaWithStatus>,
    ): MediaSearchOutcome {
        if (!ContentAccessAuthority.isCurrent(scope)) return authorityFailure(query)
        if (hits.isEmpty()) return MediaSearchOutcome.NoResults(query)

        var resolved = hits.associateWith { hit -> cache.resolve(scope, hit.id) }
        val missingGroups = resolved.filterValues { it == null }
            .keys
            .map { it.id.resyncGroup() }
            .distinct()
        val resyncSummaries = mutableMapOf<CachedMediaType, CachedMediaResyncSummary>()

        for (group in missingGroups) {
            val representative = resolved.keys.firstOrNull { it.id.resyncGroup() == group } ?: continue
            resyncSummaries[group] = cache.resync(scope, representative.id)
            currentCoroutineContext().ensureActive()
            if (!ContentAccessAuthority.isCurrent(scope)) return authorityFailure(query)
        }

        if (resyncSummaries.isNotEmpty()) {
            resolved = hits.associateWith { hit -> cache.resolve(scope, hit.id) }
        }

        val rows = hits.map { hit ->
            resolved[hit]?.let { reference -> reference.toRow(hit.id) }
                ?: hit.id.toCacheMiss(resyncSummaries[hit.id.resyncGroup()])
        }
        if (rows.any { it is SearchResultRow.Resolved && !ContentAccessAuthority.permits(scope, it.libraryId) }) return authorityFailure(query)
        if (!ContentAccessAuthority.isCurrent(scope)) return authorityFailure(query)

        return MediaSearchOutcome.Results(
            query = query,
            rows = rows,
            staleCache = cache.freshness(scope).isStaleForSearch,
        )
    }

    private fun SearchMediaId.resyncGroup(): CachedMediaType = when (type) {
        SearchMediaType.Movie -> CachedMediaType.Movie
        SearchMediaType.Series,
        SearchMediaType.Season,
        SearchMediaType.Episode -> CachedMediaType.Series
    }

    private fun CachedMediaReference.toRow(sourceId: SearchMediaId): SearchResultRow.Resolved = when (this) {
        is CachedMediaReference.Movie -> SearchResultRow.Resolved(
            sourceId = sourceId,
            title = title,
            subtitle = "Movie • Library $libraryId",
            libraryId = libraryId,
            imageKey = imageKey,
            publicFallbackPath = publicFallbackPath,
            target = SearchDetailTarget(SearchMediaType.Movie, id, libraryId),
        )
        is CachedMediaReference.Series -> SearchResultRow.Resolved(
            sourceId = sourceId,
            title = title,
            subtitle = "Series • Library $libraryId",
            libraryId = libraryId,
            imageKey = imageKey,
            publicFallbackPath = publicFallbackPath,
            target = SearchDetailTarget(SearchMediaType.Series, id, libraryId),
        )
        is CachedMediaReference.Season -> SearchResultRow.Resolved(
            sourceId = sourceId,
            title = title,
            subtitle = "Season $seasonNumber • Opens series detail",
            libraryId = libraryId,
            imageKey = imageKey,
            publicFallbackPath = publicFallbackPath,
            target = SearchDetailTarget(SearchMediaType.Series, seriesId, libraryId, selectedSeasonId = id),
        )
        is CachedMediaReference.Episode -> SearchResultRow.Resolved(
            sourceId = sourceId,
            title = title,
            subtitle = listOfNotNull(seriesTitle?.takeIf { it.isNotBlank() },
                "S${seasonNumber.toString().padStart(2, '0')} E${episodeNumber.toString().padStart(2, '0')} • Episode").joinToString(" • "),
            libraryId = libraryId,
            imageKey = imageKey,
            publicFallbackPath = publicFallbackPath,
            target = SearchDetailTarget(SearchMediaType.Episode, id, libraryId),
            seriesTitle = seriesTitle?.takeIf { it.isNotBlank() },
        )
    }

    private fun SearchMediaId.toCacheMiss(summary: CachedMediaResyncSummary?): SearchResultRow.CacheMiss {
        val typeLabel = type.routeSegment.replaceFirstChar { it.uppercase() }
        val libraryKind = if (type == SearchMediaType.Movie) "movie" else "series"
        val attempted = summary?.attemptedLibraryIds.orEmpty()
        val resyncCopy = when {
            summary == null -> "No accessible $libraryKind libraries were available for bounded resync."
            attempted.isEmpty() -> "Bounded resync found no accessible $libraryKind library to refresh."
            summary.bounded -> "Retried ${attempted.size} matching $libraryKind library cache(s); more libraries are available, so retry remains bounded."
            else -> "Retried ${attempted.size} matching $libraryKind library cache(s)."
        }
        return SearchResultRow.CacheMiss(
            sourceId = this,
            title = "$typeLabel unavailable in cache",
            message = "$resyncCopy Search results are kept visible so this miss can be repaired instead of silently dropped.",
            retryable = true,
            attemptedLibraryIds = attempted,
        )
    }

    private val LibraryFreshness.isStaleForSearch: Boolean
        get() = this is LibraryFreshness.StaleOffline ||
            this is LibraryFreshness.SeriesCacheIncomplete ||
            this is LibraryFreshness.CorruptRebuilding ||
            this is LibraryFreshness.ErrorRetryable
}

fun SearchMediaId.toCachedLookupKey(): CachedMediaLookupKey = CachedMediaLookupKey(
    type = when (type) {
        SearchMediaType.Movie -> CachedMediaType.Movie
        SearchMediaType.Series -> CachedMediaType.Series
        SearchMediaType.Season -> CachedMediaType.Season
        SearchMediaType.Episode -> CachedMediaType.Episode
    },
    id = id,
)

sealed interface MediaSearchOutcome {
    data object Idle : MediaSearchOutcome
    data class NoResults(val query: String) : MediaSearchOutcome
    data class Results(
        val query: String,
        val rows: List<SearchResultRow>,
        val staleCache: Boolean,
        val nextCursor: String? = null,
        val totalGroups: Int = rows.size,
        val discoveryCoverage: String? = null,
        val discoveryNotices: List<String> = emptyList(),
        val discoverySelectionContractVersion: Long? = null,
        val discoveryEligibility: DiscoveryEligibility? = null,
        val discoveryCurrentExplanationSupported: Boolean = false,
        val discoveryCurrentExplanations: Map<SearchMediaId, String> = emptyMap(),
    ) : MediaSearchOutcome {
        // Guard again when rendering retained/restored outcomes, not only at decode.
        fun interpretationFor(row: SearchResultRow.Resolved): String? =
            when {
                discoverySelectionContractVersion == 2L -> row.discoveryInterpretation
                discoverySelectionContractVersion == 5L && discoveryCurrentExplanationSupported ->
                    discoveryCurrentExplanations[row.sourceId]?.takeIf { it == row.discoveryInterpretation }
                else -> null
            }

        val discoveryRequirements: String?
            get() = discoveryEligibility?.takeIf { it.version == 1L }?.filters?.let { filters ->
                buildList {
                    when {
                        filters.minYear != null && filters.maxYear != null -> add("Released ${filters.minYear}–${filters.maxYear}")
                        filters.minYear != null -> add("Released from ${filters.minYear}")
                        filters.maxYear != null -> add("Released through ${filters.maxYear}")
                    }
                    if (filters.genresAll.isNotEmpty()) add(filters.genresAll.joinToString(" + "))
                    if (filters.genresAny.isNotEmpty()) add(filters.genresAny.joinToString(" or "))
                    filters.maxRuntimeMinutes?.let { add("Up to $it min") }
                }.takeIf { it.isNotEmpty() }?.joinToString(" · ")
            }

        val discoveryExplanationNotice: String?
            get() = when {
                discoveryCoverage == null || discoverySelectionContractVersion == 2L ||
                    (discoverySelectionContractVersion == 5L && discoveryCurrentExplanationSupported) -> null
                discoverySelectionContractVersion == null -> "Older result explanations are hidden."
                else -> "This result uses an unsupported explanation format."
            }
    }
    data class Failure(
        val query: String,
        val kind: SearchFailureKind,
        val message: String,
        val retryable: Boolean,
    ) : MediaSearchOutcome
}

enum class SearchFailureKind {
    Http,
    NetworkOffline,
    Server,
    InvalidResponse,
}

sealed interface SearchResultRow {
    val sourceId: SearchMediaId

    data class Resolved(
        override val sourceId: SearchMediaId,
        val title: String,
        val subtitle: String,
        val libraryId: String,
        val imageKey: ImageRequestKey?,
        val publicFallbackPath: String?,
        val target: SearchDetailTarget,
        val groupId: String? = null,
        val isEpisodeMatch: Boolean = false,
        val discoveryFacts: List<String> = emptyList(),
        val discoveryInterpretation: String? = null,
        val seriesTitle: String? = null,
        val searchSection: SearchResultSection? = null,
        val highlightTitle: Boolean = false,
    ) : SearchResultRow

    data class CacheMiss(
        override val sourceId: SearchMediaId,
        val title: String,
        val message: String,
        val retryable: Boolean,
        val attemptedLibraryIds: List<String>,
    ) : SearchResultRow
}

data class SearchDetailTarget(
    val mediaType: SearchMediaType,
    val mediaId: String,
    val libraryId: String?,
    val selectedSeasonId: String? = null,
)

/** Fail before dispatch when a hard Search filter cannot be represented exactly. */
internal fun SearchMediaFilters.toDiscoveryFilters(): DiscoveryHardFilters {
    require(watchStatus == null && ratingRange == null && resolutionRange == null) {
        "Start a new idea without rating, resolution or watch-status filters."
    }
    val kinds = when (mediaType?.lowercase()) {
        null -> emptyList()
        "movie" -> listOf("movie")
        "series" -> listOf("series")
        else -> throw IllegalArgumentException("Collections include movies and series. Start a new idea without episode or season filters.")
    }
    val range = yearRange?.let { raw ->
        val obj = raw as? JsonObject ?: throw IllegalArgumentException("The year filter is invalid. Adjust it or use Search.")
        val min = obj["min"]?.jsonPrimitive?.intOrNull
        val max = obj["max"]?.jsonPrimitive?.intOrNull
        require(min != null && max != null && min <= max) { "The year filter is invalid. Adjust it or use Search." }
        min to max
    }
    return DiscoveryHardFilters(mediaKinds = kinds, genresAny = genres, minYear = range?.first, maxYear = range?.second, availableOnly = true)
}

private fun GlobalSearchCard.toSearchRow(groupId: String, child: Boolean, match: GlobalSearchMatch?, episodeCount: Int,
    section: SearchResultSection): SearchResultRow.Resolved = toServerRow(groupId, child,
        match?.label?.takeUnless { it == "Title match" } ?: if (match == null) "Matching episodes" else "", episodeCount)
    .copy(searchSection = section, highlightTitle = match?.field == "title" && match.tier != "strong_fuzzy")

internal fun GlobalSearchCard.toServerRow(groupId: String, child: Boolean, evidence: String, episodeCount: Int): SearchResultRow.Resolved = SearchResultRow.Resolved(
        sourceId = mediaId,
        title = if (child) "↳ $title" else title,
        subtitle = listOfNotNull(
            subtitle,
            year?.toString(),
            evidence.takeUnless { it.isBlank() || it == "Matching episodes" && episodeCount > 0 },
            if (episodeCount > 0) "$episodeCount matching ${if (episodeCount == 1) "episode" else "episodes"}" else null,
        ).joinToString(" • "),
        libraryId = libraryId,
        imageKey = posterIid?.let { ImageRequestKey(it, if (child) BrowseImageCategory.Episode else BrowseImageCategory.Poster) },
        publicFallbackPath = posterPath,
        target = SearchDetailTarget(mediaId.type, mediaId.id, libraryId),
        groupId = groupId,
        isEpisodeMatch = child,
    )


internal fun DiscoveryProposal.searchOutcome(query: String): MediaSearchOutcome.Results {
    val explanations = if (supportsCurrentExplanation) choices.mapNotNull { choice ->
        choice.selectionRationale?.displayText()?.let { choice.mediaId to it }
    }.toMap() else emptyMap()
    val rows = choices.map { choice -> choice.card!!.toServerRow(choice.card.id, false, "", 0).copy(discoveryFacts = choice.facts, discoveryInterpretation = if (selectionContractVersion == 2L) choice.interpretation else explanations[choice.mediaId]) }
    return MediaSearchOutcome.Results(query, rows, staleCache = false, totalGroups = rows.size,
        discoveryCoverage = buildList {
            add("${coverage.scannedWorks} scanned")
            coverage.eligibleWorks?.let { add("$it eligible") }
            add("${coverage.candidateWorks} considered")
            if (!coverage.complete) add("Partial scan")
        }.joinToString(" · "), discoveryNotices = notices,
        discoverySelectionContractVersion = selectionContractVersion, discoveryEligibility = eligibility,
        discoveryCurrentExplanationSupported = supportsCurrentExplanation, discoveryCurrentExplanations = explanations)
}
