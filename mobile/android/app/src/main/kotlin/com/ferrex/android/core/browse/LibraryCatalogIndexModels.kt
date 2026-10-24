package com.ferrex.android.core.browse

import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionCardSummary
import com.ferrex.android.core.collections.CollectionBrowseObservation
import com.ferrex.android.core.collections.CollectionAuthoringAuthority
import com.ferrex.android.core.collections.collectionCanonicalHash
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.library.toUuidString
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.serialization.Serializable
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.json.*
import java.util.UUID

internal const val LIBRARY_INDEX_MAX_MEMBERS = 100_000
internal const val LIBRARY_INDEX_MAX_BYTES = 32 * 1024 * 1024
private val SCOPED_INDEX_KINDS = setOf("movie", "series")
private val COLLECTION_INDEX_KINDS = setOf(null, "movie", "series")
// CollectionMediaId's init requires UUID.fromString(id).toString() == id, so every id is already in
// canonical lowercase form and "is the nil UUID" is exactly this string comparison.
private const val NIL_UUID = "00000000-0000-0000-0000-000000000000"

internal data class LibraryIndexBinding(val route: RouteRestoreBinding, val policy: Long, val corpus: Long) {
    val origin get() = route.identity.serverUrl
    fun matchesCache(scope: ServerCacheScope?): Boolean = scope != null &&
        scope.canonicalServerUrl == origin && scope.userId == route.identity.accountId &&
        scope.authorizationKey == route.grantKey && scope.authorizationEpoch == route.epoch
    companion object {
        fun current(session: SessionState, state: ContentAccessState): LibraryIndexBinding? {
            val route = RouteRestoreBinding.current(session, state, System.currentTimeMillis()) ?: return null
            val grant = state.snapshot ?: return null
            return LibraryIndexBinding(route, grant.policyRevision, grant.corpusRevision)
        }
    }
}
internal class LibraryIndexCredentials(val bearer: String, val stillCurrent: () -> Boolean)

@Serializable internal data class LibraryIndexCapabilities(
    val schema_version: Int,
    val all_libraries_v1: Boolean = false,
    val library_scoped_indices_v1: Boolean = false,
    val supported_sorts: List<String> = emptyList(),
    val supported_filter_modes: List<String> = emptyList(),
    val max_members: Int = 0,
) {
    fun supports(sort: MovieSortMode, filter: MovieFilterMode): Boolean =
        supports(LibraryBrowseQuery.from(sort, filter))
    fun supports(sort: SeriesSortMode, filter: SeriesFilterMode): Boolean =
        supports(LibraryBrowseQuery.from(sort, filter))
    private val usable get() =
        schema_version == 1 && all_libraries_v1 && library_scoped_indices_v1 && max_members > 0 &&
            supported_sorts.size <= 32 && supported_filter_modes.size <= 32
    val availableSortFields get() = if (usable) BrowseSortField.entries.filter { it.wire in supported_sorts } else emptyList()
    val availableFilterFields get() = if (usable) BrowseFilterField.entries.filter { it.capability in supported_filter_modes } else emptyList()
    private val allUsable get() = schema_version == 1 && all_libraries_v1 && max_members in 1..LIBRARY_INDEX_MAX_MEMBERS &&
        supported_sorts.size <= 32 && supported_filter_modes.size <= 32
    val availableCollectionSortFields get() = if (allUsable) BrowseSortField.entries.filter { it.wire in supported_sorts } else emptyList()
    val availableCollectionFilterFields get() = if (allUsable) BrowseFilterField.entries.filter { it.capability in supported_filter_modes } else emptyList()
    fun supports(query: LibraryBrowseQuery): Boolean = runCatching {
        val q = query.canonical()
        usable && q.sort in availableSortFields && supported_filter_modes.containsAll(q.requiredFilterModes)
    }.getOrDefault(false)
    fun supportsAllForCollection(query: LibraryBrowseQuery): Boolean = runCatching {
        val q = query.canonical()
        schema_version == 1 && all_libraries_v1 && max_members in 1..LIBRARY_INDEX_MAX_MEMBERS &&
            supported_sorts.size <= 32 && supported_filter_modes.size <= 32 &&
            q.sort.wire in supported_sorts && supported_filter_modes.containsAll(q.requiredFilterModes)
    }.getOrDefault(false)
}

@Serializable internal data class MovieFilterIndicesRequest(
    val media_type: String? = "movie", val genres: List<String> = emptyList(),
    val year_range: ScalarRange? = null, val rating_range: ScalarRange? = null,
    val resolution_range: ScalarRange? = null, val watch_status: BrowseWatchStatus? = null, val search: String? = null,
    val sort: String, val order: String,
) {
    fun query() = LibraryBrowseQuery(BrowseSortField.entries.first { it.wire == sort },
        BrowseSortDirection.entries.first { it.wire == order }, genres, year_range, rating_range,
        resolution_range, watch_status, search).canonical()
}
@Serializable internal data class ScalarRange(val min: Int, val max: Int)
@OptIn(ExperimentalSerializationApi::class)
@Serializable internal data class LibraryCatalogRequest(
    val schema_version: Int = 1, val request_id: String,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val library_id: String? = null,
    val filters: MovieFilterIndicesRequest, val expected: LibraryIndexStamp? = null,
) {
    companion object {
        fun forCollection(query: LibraryBrowseQuery, mediaType: BrowseMediaType?, expected: LibraryIndexStamp? = null): LibraryCatalogRequest {
            require(mediaType in setOf(null, BrowseMediaType.Movie, BrowseMediaType.Series))
            return LibraryCatalogRequest(request_id = UUID.randomUUID().toString(),
                filters = query.requestFilters(BrowseMediaType.Movie).copy(media_type = mediaType?.routeValue), expected = expected)
        }
        fun create(library: String, kind: BrowseMediaType, query: LibraryBrowseQuery) = LibraryCatalogRequest(
            request_id = UUID.randomUUID().toString(), library_id = library, filters = query.requestFilters(kind))
        fun create(library: String, sort: MovieSortMode, filter: MovieFilterMode) = LibraryCatalogRequest(
            request_id = UUID.randomUUID().toString(), library_id = library,
            filters = MovieFilterIndicesRequest(sort = sort.endpointSort,
                order = if (sort.endpointOrder == "desc") "descending" else "ascending",
                rating_range = if (filter == MovieFilterMode.HighRated) ScalarRange(70, 100) else null),
        )
        fun create(library: String, sort: SeriesSortMode, filter: SeriesFilterMode) = LibraryCatalogRequest(
            request_id = UUID.randomUUID().toString(), library_id = library,
            filters = MovieFilterIndicesRequest(media_type = "series", sort = sort.endpointSort, order = sort.endpointOrder,
                rating_range = if (filter == SeriesFilterMode.HighRated) ScalarRange(70, 100) else null),
        )
    }
}
@Serializable internal data class LibraryIndexStamp(
    val account_id: String, val server_id: String, val policy_revision: Long, val corpus_revision: Long,
    val catalog_sequence: Long, val watch_sequence: Long,
)
@Serializable internal data class LibraryCatalogEntry(val media_id: CollectionMediaId, val library_id: String)
@Serializable internal data class LibraryPartitionCount(val total: Int, val matched: Int)
@Serializable internal data class LibraryPartitionCounts(val movies: LibraryPartitionCount, val series: LibraryPartitionCount)
@Serializable internal data class LibraryCatalogResponse(
    val schema_version: Int, val request_id: String, val stamp: LibraryIndexStamp,
    val items: List<LibraryCatalogEntry>, val movies: List<Int>, val series: List<Int>,
    val counts: LibraryPartitionCounts, val complete: Boolean,
    val normalized_query: JsonObject? = null,
    val observation: CollectionBrowseObservation? = null,
) {
    fun validate(binding: LibraryIndexBinding, request: LibraryCatalogRequest, maximum: Int) {
        val library = requireNotNull(request.library_id)
        require(schema_version == 1 && request_id == request.request_id && complete)
        require(UUID.fromString(request_id).toString() == request_id && UUID.fromString(request_id) != UUID(0, 0))
        require(library in binding.route.permittedLibraries)
        require(listOf(stamp.account_id, stamp.server_id, library).all { UUID.fromString(it).toString() == it && UUID.fromString(it) != UUID(0, 0) })
        require(stamp.account_id == binding.route.identity.accountId && stamp.server_id == binding.route.identity.serverId &&
            stamp.policy_revision == binding.policy && stamp.corpus_revision == binding.corpus &&
            stamp.catalog_sequence >= 0 && stamp.watch_sequence >= 0)
        require(items.size <= minOf(maximum, LIBRARY_INDEX_MAX_MEMBERS) && items.map { it.media_id }.toSet().size == items.size)
        val kind = requireNotNull(request.filters.media_type)
        require(kind in SCOPED_INDEX_KINDS)
        require(items.all { it.library_id == request.library_id && it.media_id.kind == kind && it.media_id.id != NIL_UUID })
        // These positions belong only to this response's identity vector, never to the batch accessor.
        val positions = if (kind == "movie") movies else series
        val otherPositions = if (kind == "movie") series else movies
        val count = if (kind == "movie") counts.movies else counts.series
        val otherCount = if (kind == "movie") counts.series else counts.movies
        require(positions.size == items.size && positions.isIdentityVector() && otherPositions.isEmpty())
        require(count.matched == items.size && count.total >= count.matched && otherCount.total == 0 && otherCount.matched == 0)
        val submitted = request.filters.query()
        if (!submitted.narrowsMembership) require(count.total == items.size)
        // A scoped response always includes its normalized controls, including for an empty library.
        require(normalized_query == submitted.normalizedQuery(library, BrowseMediaType.fromApi(kind)))
    }
    /** Internal collection view; concrete Browse never calls or borrows this scope. */
    fun validateAllForCollection(binding: LibraryIndexBinding, request: LibraryCatalogRequest, maximum: Int) {
        require(request.library_id == null && request.schema_version == 1)
        require(schema_version == 1 && request_id == request.request_id && complete)
        fun uuid(value: String) = UUID.fromString(value).let { it.toString() == value && it != UUID(0, 0) }
        require(uuid(request_id) && uuid(stamp.account_id) && uuid(stamp.server_id))
        require(stamp.account_id == binding.route.identity.accountId && stamp.server_id == binding.route.identity.serverId &&
            stamp.policy_revision == binding.policy && stamp.corpus_revision == binding.corpus &&
            stamp.catalog_sequence >= 0 && stamp.watch_sequence >= 0 && (request.expected == null || request.expected == stamp))
        require(maximum in 1..LIBRARY_INDEX_MAX_MEMBERS && items.size <= maximum && items.map { it.media_id }.distinct().size == items.size)
        val kind = request.filters.media_type
        require(kind in COLLECTION_INDEX_KINDS)
        require(items.all { uuid(it.library_id) && it.library_id in binding.route.permittedLibraries && uuid(it.media_id.id) &&
            it.media_id.kind in SCOPED_INDEX_KINDS && (kind == null || it.media_id.kind == kind) })
        require(movies == items.indices.filter { items[it].media_id.kind == "movie" } &&
            series == items.indices.filter { items[it].media_id.kind == "series" })
        require(counts.movies.matched == movies.size && counts.series.matched == series.size &&
            counts.movies.total >= counts.movies.matched && counts.series.total >= counts.series.matched)
        val query = request.filters.query()
        if (!query.narrowsMembership) {
            if (kind == null || kind == "movie") require(counts.movies.total == movies.size)
            if (kind == null || kind == "series") require(counts.series.total == series.size)
        }
        if (binding.route.permittedLibraries.isEmpty()) {
            require(items.isEmpty() && counts.movies.total == 0 && counts.series.total == 0 && normalized_query == null && observation == null)
        } else {
            require(binding.route.permittedLibraries.all(::uuid))
            val normalized = query.normalizedAllForCollection(binding.route.permittedLibraries, kind?.let(BrowseMediaType::fromApi))
            require(normalized_query == normalized)
            val proof = requireNotNull(observation)
            require(proof.authority == CollectionAuthoringAuthority(stamp.server_id, stamp.policy_revision, stamp.corpus_revision) &&
                proof.query_hash == collectionCanonicalHash(normalized) && proof.member_count == items.size &&
                proof.ordered_membership_hash == collectionCanonicalHash(indexJson.encodeToJsonElement(items.map { it.media_id })))
        }
    }
}

/** positions[i] == i for every i; an index loop instead of boxing an IndexedValue per member. */
private fun List<Int>.isIdentityVector(): Boolean {
    for (index in indices) if (this[index] != index) return false
    return true
}

/** Shared scalar result for reviewed rich controls; existing preset callers retain their adapters. */
internal data class ResolvedLibraryQueryIndex(
    val binding: LibraryIndexBinding, val library: LibraryInfo, val query: LibraryBrowseQuery,
    val capabilities: LibraryIndexCapabilities, val stamp: LibraryIndexStamp,
    val items: List<LibraryCatalogEntry>, val counts: LibraryPartitionCount, val generation: Long,
)

internal data class ResolvedLibraryMovieOrder(
    val binding: LibraryIndexBinding, val library: CachedMovieLibrary,
    val sort: MovieSortMode, val filter: MovieFilterMode, val stamp: LibraryIndexStamp,
    val cards: List<LibraryMediaCard>, val generation: Long = 0,
)

internal data class ResolvedLibrarySeriesIndex(
    val binding: LibraryIndexBinding, val library: LibraryInfo,
    val sort: SeriesSortMode, val filter: SeriesFilterMode, val stamp: LibraryIndexStamp,
    val items: List<LibraryCatalogEntry>, val generation: Long = 0,
)

/** One identity lookup/map per response/cache generation; no sorting or mapping in a render loop. */
internal fun resolveLibraryMovieOrder(
    items: List<LibraryCatalogEntry>, binding: LibraryIndexBinding, library: CachedMovieLibrary,
    sort: MovieSortMode, filter: MovieFilterMode, stamp: LibraryIndexStamp, backdropSize: BackdropImageSize?,
): LibraryIndexResult<ResolvedLibraryMovieOrder> {
    return when (val resolved = resolveLibraryMovieCards(items, library, backdropSize)) {
        is LibraryIndexResult.Success -> LibraryIndexResult.Success(ResolvedLibraryMovieOrder(binding, library, sort, filter, stamp, resolved.value))
        is LibraryIndexResult.Failure -> resolved
        is LibraryIndexResult.Unsupported -> resolved
        is LibraryIndexResult.Preparing -> resolved
        is LibraryIndexResult.Incomplete -> resolved
    }
}

internal fun libraryEntryKey(entry: LibraryCatalogEntry) = "${entry.media_id.kind}:${entry.library_id}:${entry.media_id.id}"

/** The validated index owns every position; archive coverage is only a presentation fast path. */
internal fun movieIndexCards(library: LibraryInfo, items: List<LibraryCatalogEntry>,
    summaries: Map<CollectionMediaId, CollectionCardSummary>, cached: CachedMovieLibrary?,
    backdropSize: BackdropImageSize?): List<LibraryMediaCard> {
    val unambiguousCache = unambiguousMovieCache(library, cached)
    return items.map { entry -> movieIndexCard(library, entry, summaries, unambiguousCache, backdropSize) }
}

/** The archive is only a fast path when it is this library's and every cached movie identity is distinct. */
internal fun unambiguousMovieCache(library: LibraryInfo, cached: CachedMovieLibrary?): CachedMovieLibrary? =
    cached?.takeIf { it.library.id == library.id && it.accessor.distinctMovieIdentityCount == it.accessor.movieCount }

/**
 * One position's card. [movieIndexCards] and [LibraryIndexCardOverlay] both use exactly this function, and it reads
 * [summaries] only through summaries[entry.media_id], which is what makes the overlay's per-identity diff sufficient.
 */
internal fun movieIndexCard(library: LibraryInfo, entry: LibraryCatalogEntry,
    summaries: Map<CollectionMediaId, CollectionCardSummary>, unambiguousCache: CachedMovieLibrary?,
    backdropSize: BackdropImageSize?): LibraryMediaCard {
    val summary = summaries[entry.media_id]
    val card = if (summary != null) summary.takeIf { it.library_id == entry.library_id }?.card(backdropSize)
    else unambiguousCache?.accessor?.movieById(entry.media_id.id)
        ?.takeIf { it.libraryId.toUuidString() == entry.library_id }
        ?.let { LibraryBrowseModels.movieCard(library, it, backdropSize) }
    return card?.copy(stableKey = libraryEntryKey(entry), libraryName = library.name)
        ?: LibraryMediaCard(libraryEntryKey(entry), if (summary != null) "Movie unavailable" else "Loading movie…", "Movie", library.name,
            MediaRouteArgs(BrowseMediaType.Movie, entry.media_id.id, entry.library_id, BrowseSourceSurface.LibraryGrid), null, null, null)
}

private fun orderMatchesCache(order: ResolvedLibraryQueryIndex?, scope: ServerCacheScope?) = order?.binding?.matchesCache(scope) == true

/**
 * Remembers one consistent (base inputs, summaries used, cards) snapshot for a scoped Browse order.
 *
 * The summary controller publishes a new map (at most 256 entries) for every viewport batch, while the order holds up to
 * 100k members. Every card is a pure function of its entry, the base inputs and summaries[entry.media_id] (see
 * [movieIndexCard]/[seriesIndexCard]), so when only the summaries change, rebuilding the positions whose media_id was
 * added, replaced or evicted yields exactly the full rebuild while unchanged cards stay reference-equal. Any change of
 * order identity (library, items, generation), cache identity, cache-scope match or backdrop size recomputes every position.
 * Plain memo, not state: it holds no MutableState and is only called from a remember block on the composition thread.
 */
internal class LibraryIndexCardOverlay(
    private val movieCard: (LibraryInfo, LibraryCatalogEntry, Map<CollectionMediaId, CollectionCardSummary>, CachedMovieLibrary?, BackdropImageSize?) -> LibraryMediaCard = ::movieIndexCard,
    private val seriesCard: (LibraryInfo, LibraryCatalogEntry, Map<CollectionMediaId, CollectionCardSummary>, CachedSeriesLibrary?, BackdropImageSize?) -> LibraryMediaCard = ::seriesIndexCard,
) {
    private class Snapshot(
        val order: ResolvedLibraryQueryIndex?, val movieCache: CachedMovieLibrary?, val seriesCache: CachedSeriesLibrary?,
        /** The only use of the cache scope: whether this order's grant may read the archive caches at all. */
        val cacheMatches: Boolean, val backdropSize: BackdropImageSize?,
        val entryCard: ((LibraryCatalogEntry, Map<CollectionMediaId, CollectionCardSummary>) -> LibraryMediaCard)?,
        /** media_id -> every position holding it (duplicates allowed); built on the first overlay of this base. */
        val positions: Lazy<Map<CollectionMediaId, IntArray>>,
        val summaries: Map<CollectionMediaId, CollectionCardSummary>, val cards: List<LibraryMediaCard>,
    ) {
        fun sameBase(order: ResolvedLibraryQueryIndex?, movieCache: CachedMovieLibrary?, seriesCache: CachedSeriesLibrary?,
                     cacheScope: ServerCacheScope?, backdropSize: BackdropImageSize?) =
            this.order === order && this.movieCache === movieCache && this.seriesCache === seriesCache &&
                this.cacheMatches == orderMatchesCache(order, cacheScope) && this.backdropSize == backdropSize
        fun with(summaries: Map<CollectionMediaId, CollectionCardSummary>, cards: List<LibraryMediaCard>) =
            Snapshot(order, movieCache, seriesCache, cacheMatches, backdropSize, entryCard, positions, summaries, cards)
    }
    private var last: Snapshot? = null

    fun cards(order: ResolvedLibraryQueryIndex?, summaries: Map<CollectionMediaId, CollectionCardSummary>,
              movieCache: CachedMovieLibrary?, seriesCache: CachedSeriesLibrary?, cacheScope: ServerCacheScope?,
              backdropSize: BackdropImageSize?): List<LibraryMediaCard> {
        val previous = last
        val next = if (previous != null && previous.sameBase(order, movieCache, seriesCache, cacheScope, backdropSize))
            overlay(previous, summaries) else base(order, summaries, movieCache, seriesCache, cacheScope, backdropSize)
        last = next
        return next.cards
    }

    private fun base(order: ResolvedLibraryQueryIndex?, summaries: Map<CollectionMediaId, CollectionCardSummary>,
                     movieCache: CachedMovieLibrary?, seriesCache: CachedSeriesLibrary?, cacheScope: ServerCacheScope?,
                     backdropSize: BackdropImageSize?): Snapshot {
        val cacheMatches = orderMatchesCache(order, cacheScope)
        val entryCard: ((LibraryCatalogEntry, Map<CollectionMediaId, CollectionCardSummary>) -> LibraryMediaCard)? = when (order?.library?.kind) {
            LibraryKind.Movies -> {
                val library = order.library
                val cache = unambiguousMovieCache(library, movieCache?.takeIf { cacheMatches })
                val build: (LibraryCatalogEntry, Map<CollectionMediaId, CollectionCardSummary>) -> LibraryMediaCard =
                    { entry, current -> movieCard(library, entry, current, cache, backdropSize) }
                build
            }
            LibraryKind.Series -> {
                val library = order.library
                val cache = seriesCache?.takeIf { cacheMatches }
                val build: (LibraryCatalogEntry, Map<CollectionMediaId, CollectionCardSummary>) -> LibraryMediaCard =
                    { entry, current -> seriesCard(library, entry, current, cache, backdropSize) }
                build
            }
            else -> null
        }
        val items = order?.items.orEmpty()
        val cards = if (entryCard == null) emptyList() else items.map { entryCard(it, summaries) }
        val positions = lazy(LazyThreadSafetyMode.NONE) {
            val map = HashMap<CollectionMediaId, IntArray>(items.size * 4 / 3 + 1)
            items.forEachIndexed { index, entry ->
                val existing = map[entry.media_id]
                map[entry.media_id] = if (existing == null) intArrayOf(index) else existing + index
            }
            map
        }
        return Snapshot(order, movieCache, seriesCache, cacheMatches, backdropSize, entryCard, positions, summaries, cards)
    }

    private fun overlay(previous: Snapshot, summaries: Map<CollectionMediaId, CollectionCardSummary>): Snapshot {
        val before = previous.summaries
        if (before === summaries) return previous
        val entryCard = previous.entryCard ?: return previous.with(summaries, previous.cards)
        val items = previous.order?.items.orEmpty()
        val changed = ArrayList<CollectionMediaId>()
        for ((id, summary) in summaries) if (before[id] != summary) changed += id // added or replaced
        for (id in before.keys) if (id !in summaries) changed += id // evicted by the 256-entry cap
        if (changed.isEmpty()) return previous.with(summaries, previous.cards)
        val positions = previous.positions.value
        var cards: ArrayList<LibraryMediaCard>? = null
        for (id in changed) {
            val at = positions[id] ?: continue
            val target = cards ?: ArrayList(previous.cards).also { cards = it }
            for (index in at) target[index] = entryCard(items[index], summaries)
        }
        return previous.with(summaries, cards ?: previous.cards)
    }
}

internal fun resolveLibraryMovieCards(items: List<LibraryCatalogEntry>, library: CachedMovieLibrary,
    backdropSize: BackdropImageSize?): LibraryIndexResult<List<LibraryMediaCard>> {
    if (library.accessor.distinctMovieIdentityCount != library.accessor.movieCount) return LibraryIndexResult.Failure("Cached movie identities are ambiguous")
    val cards = ArrayList<LibraryMediaCard>(items.size)
    var missing = 0
    for (entry in items) {
        val movie = library.accessor.movieById(entry.media_id.id)
        if (movie == null) missing++ else {
            if (movie.libraryId.toUuidString() != entry.library_id) return LibraryIndexResult.Failure("Cached movie belongs to a different library")
            cards += LibraryBrowseModels.movieCard(library.library, movie, backdropSize)
        }
    }
    if (missing != 0) return LibraryIndexResult.Incomplete(items.size, cards.size, missing)
    return LibraryIndexResult.Success(cards)
}
