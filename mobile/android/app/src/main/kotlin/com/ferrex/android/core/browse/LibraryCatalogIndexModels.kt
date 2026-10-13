package com.ferrex.android.core.browse

import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.library.toUuidString
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*
import java.util.UUID

internal const val LIBRARY_INDEX_MAX_MEMBERS = 100_000
internal const val LIBRARY_INDEX_MAX_BYTES = 32 * 1024 * 1024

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
    fun supports(query: LibraryBrowseQuery): Boolean = runCatching {
        val q = query.canonical()
        usable && q.sort in availableSortFields && supported_filter_modes.containsAll(q.requiredFilterModes)
    }.getOrDefault(false)
}

@Serializable internal data class MovieFilterIndicesRequest(
    val media_type: String = "movie", val genres: List<String> = emptyList(),
    val year_range: ScalarRange? = null, val rating_range: ScalarRange? = null,
    val resolution_range: ScalarRange? = null, val watch_status: BrowseWatchStatus? = null, val search: String? = null,
    val sort: String, val order: String,
) {
    fun query() = LibraryBrowseQuery(BrowseSortField.entries.first { it.wire == sort },
        BrowseSortDirection.entries.first { it.wire == order }, genres, year_range, rating_range,
        resolution_range, watch_status, search).canonical()
}
@Serializable internal data class ScalarRange(val min: Int, val max: Int)
@Serializable internal data class LibraryCatalogRequest(
    val schema_version: Int = 1, val request_id: String, val library_id: String,
    val filters: MovieFilterIndicesRequest, val expected: LibraryIndexStamp? = null,
) {
    companion object {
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
) {
    fun validate(binding: LibraryIndexBinding, request: LibraryCatalogRequest, maximum: Int) {
        require(schema_version == 1 && request_id == request.request_id && complete)
        require(UUID.fromString(request_id).toString() == request_id && UUID.fromString(request_id) != UUID(0, 0))
        require(request.library_id in binding.route.permittedLibraries)
        require(listOf(stamp.account_id, stamp.server_id, request.library_id).all { UUID.fromString(it).toString() == it && UUID.fromString(it) != UUID(0, 0) })
        require(stamp.account_id == binding.route.identity.accountId && stamp.server_id == binding.route.identity.serverId &&
            stamp.policy_revision == binding.policy && stamp.corpus_revision == binding.corpus &&
            stamp.catalog_sequence >= 0 && stamp.watch_sequence >= 0)
        require(items.size <= minOf(maximum, LIBRARY_INDEX_MAX_MEMBERS) && items.map { it.media_id }.toSet().size == items.size)
        val kind = request.filters.media_type
        require(kind in setOf("movie", "series"))
        require(items.all { it.library_id == request.library_id && it.media_id.kind == kind && UUID.fromString(it.media_id.id) != UUID(0, 0) })
        // These positions belong only to this response's identity vector, never to the batch accessor.
        val positions = if (kind == "movie") movies else series
        val otherPositions = if (kind == "movie") series else movies
        val count = if (kind == "movie") counts.movies else counts.series
        val otherCount = if (kind == "movie") counts.series else counts.movies
        require(positions.size == items.size && positions.withIndex().all { (index, value) -> index == value } && otherPositions.isEmpty())
        require(count.matched == items.size && count.total >= count.matched && otherCount.total == 0 && otherCount.matched == 0)
        val submitted = request.filters.query()
        if (!submitted.narrowsMembership) require(count.total == items.size)
        // A scoped response always includes its normalized controls, including for an empty library.
        require(normalized_query == submitted.normalizedQuery(request.library_id, BrowseMediaType.fromApi(kind)))
    }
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
