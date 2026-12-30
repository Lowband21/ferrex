package com.ferrex.android.core.browse

import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionCardSummary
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

internal const val LIBRARY_INDEX_MAX_MEMBERS = 100_000
internal const val LIBRARY_INDEX_MAX_BYTES = 32 * 1024 * 1024

internal data class LibraryIndexBinding(val route: RouteRestoreBinding, val policy: Long, val corpus: Long) {
    val origin get() = route.identity.serverUrl
    fun matchesCache(scope: ServerCacheScope?): Boolean = scope != null &&
        scope.canonicalServerUrl == origin && scope.userId == route.identity.accountId &&
        scope.authorizationKey == route.grantKey && scope.authorizationEpoch == route.epoch
    companion object {
        fun current(session: SignedInSession?, state: ContentAccessState): LibraryIndexBinding? {
            val route = RouteRestoreBinding.current(session, state) ?: return null
            val grant = state.snapshot ?: return null
            return LibraryIndexBinding(route, grant.policyRevision, grant.corpusRevision)
        }
    }
}
internal class LibraryIndexCredentials(val bearer: String, val stillCurrent: () -> Boolean)

/**
 * What the server's index service offers this client, as ferrex-client-core reads its capabilities: [libraryReads]
 * is one library's read (schema 1, both flags, a positive member limit, at most 32 sorts and 32 filter modes as
 * sent), [allLibraryReads] the read over every library (schema 1, the all-libraries flag, a member limit of 1 to
 * 100,000, the same list limits). [sorts] and [filterModes] are the known ones the server offers, in this client's
 * order; an unknown one is dropped, never a failure.
 */
internal data class LibraryIndexCapabilities(
    val libraryReads: Boolean,
    val allLibraryReads: Boolean,
    val sorts: List<BrowseSortField>,
    val filterModes: List<BrowseFilterField>,
    val maxMembers: Int,
) {
    fun supports(sort: MovieSortMode, filter: MovieFilterMode): Boolean =
        supports(LibraryBrowseQuery.from(sort, filter))
    fun supports(sort: SeriesSortMode, filter: SeriesFilterMode): Boolean =
        supports(LibraryBrowseQuery.from(sort, filter))
    val availableSortFields get() = if (libraryReads) sorts else emptyList()
    val availableFilterFields get() = if (libraryReads) filterModes else emptyList()
    val availableCollectionSortFields get() = if (allLibraryReads) sorts else emptyList()
    val availableCollectionFilterFields get() = if (allLibraryReads) filterModes else emptyList()
    private val modes get() = filterModes.mapTo(HashSet()) { it.capability }
    fun supports(query: LibraryBrowseQuery): Boolean = runCatching {
        val q = query.canonical()
        libraryReads && q.sort in sorts && modes.containsAll(q.requiredFilterModes)
    }.getOrDefault(false)
    fun supportsAllForCollection(query: LibraryBrowseQuery): Boolean = runCatching {
        val q = query.canonical()
        allLibraryReads && q.sort in sorts && modes.containsAll(q.requiredFilterModes)
    }.getOrDefault(false)
}

/** The index request's filters; collection authoring still sends them (CollectionAuthoringModels). */
@Serializable internal data class MovieFilterIndicesRequest(
    val media_type: String? = "movie", val genres: List<String> = emptyList(),
    val year_range: ScalarRange? = null, val rating_range: ScalarRange? = null,
    val resolution_range: ScalarRange? = null, val watch_status: BrowseWatchStatus? = null, val search: String? = null,
    val sort: String, val order: String,
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val content_ratings: List<String> = emptyList(),
)
@Serializable internal data class ScalarRange(val min: Int, val max: Int)
@Serializable internal data class LibraryIndexStamp(
    val account_id: String, val server_id: String, val policy_revision: Long, val corpus_revision: Long,
    val catalog_sequence: Long, val watch_sequence: Long,
)
internal data class LibraryCatalogEntry(
    val media_id: CollectionMediaId, val library_id: String,
    val cardSort: com.ferrex.connectivity.CatalogCardSort? = null,
)
internal data class LibraryPartitionCount(val total: Int, val matched: Int)
internal data class LibraryPartitionCounts(val movies: LibraryPartitionCount, val series: LibraryPartitionCount)

/**
 * An index answer client-core decoded and checked against its request (LibraryIndexClientCore.kt): its keys in the
 * server's order, and the stamp it was read at.
 */
internal data class LibraryCatalogIndex(
    val requestId: String, val stamp: LibraryIndexStamp, val items: List<LibraryCatalogEntry>, val counts: LibraryPartitionCounts,
    val sortGroups: List<BrowseSortGroup> = emptyList(),
) {
    /** The check client-core leaves to its caller: the index was read at this session's account, server and grant. */
    fun belongsTo(binding: LibraryIndexBinding): Boolean =
        stamp.account_id == binding.route.identity.accountId && stamp.server_id == binding.route.identity.serverId &&
            stamp.policy_revision == binding.policy && stamp.corpus_revision == binding.corpus
}

/** Shared scalar result for reviewed rich controls; existing preset callers retain their adapters. */
internal data class ResolvedLibraryQueryIndex(
    val binding: LibraryIndexBinding, val library: LibraryInfo, val query: LibraryBrowseQuery,
    val capabilities: LibraryIndexCapabilities, val stamp: LibraryIndexStamp,
    val items: List<LibraryCatalogEntry>, val counts: LibraryPartitionCount, val generation: Long,
    val sortGroups: List<BrowseSortGroup> = emptyList(),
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
    return card?.copy(stableKey = libraryEntryKey(entry), libraryName = library.name, cardSort = entry.cardSort)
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
