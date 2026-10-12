package com.ferrex.android.core.browse

import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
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
        supports(sort.endpointSort, filter == MovieFilterMode.HighRated)
    fun supports(sort: SeriesSortMode, filter: SeriesFilterMode): Boolean =
        supports(sort.endpointSort, filter == SeriesFilterMode.HighRated)
    private fun supports(sort: String, rating: Boolean): Boolean =
        schema_version == 1 && all_libraries_v1 && library_scoped_indices_v1 && max_members > 0 &&
            supported_sorts.size <= 32 && supported_filter_modes.size <= 32 &&
            sort in supported_sorts && "media_type" in supported_filter_modes &&
            (!rating || "rating_range" in supported_filter_modes)
}

@Serializable internal data class MovieFilterIndicesRequest(
    val media_type: String = "movie", val genres: List<String> = emptyList(),
    val year_range: ScalarRange? = null, val rating_range: ScalarRange? = null,
    val resolution_range: ScalarRange? = null, val watch_status: String? = null, val search: String? = null,
    val sort: String, val order: String,
)
@Serializable internal data class ScalarRange(val min: Int, val max: Int)
@Serializable internal data class LibraryCatalogRequest(
    val schema_version: Int = 1, val request_id: String, val library_id: String,
    val filters: MovieFilterIndicesRequest, val expected: LibraryIndexStamp? = null,
) {
    companion object {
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
        if (request.filters.rating_range == null) require(count.total == items.size)
        // A scoped response always includes its normalized controls, including for an empty library.
        requireNotNull(normalized_query).let { query ->
            val filters = query.getValue("filters").jsonObject
            val sort = query.getValue("sort").jsonObject
            require(filters.getValue("library_ids").jsonArray.map { it.jsonPrimitive.content } == listOf(request.library_id))
            require(filters.getValue("media_type").jsonPrimitive.content == kind)
            require(filters.getValue("genres").jsonArray.isEmpty())
            require(listOf("year_range", "resolution_range", "watch_status").all { filters[it] == null || filters[it] is JsonNull })
            val rating = filters["rating_range"]?.takeUnless { it is JsonNull }?.jsonObject
            require(if (request.filters.rating_range == null) rating == null else
                rating?.get("min")?.jsonPrimitive?.int == 70 && rating?.get("max")?.jsonPrimitive?.int == 100)
            require(sort.getValue("primary").jsonPrimitive.content == request.filters.sort &&
                sort.getValue("order").jsonPrimitive.content == request.filters.order &&
                (sort["secondary"] == null || sort["secondary"] is JsonNull) &&
                (query["expression"] == null || query["expression"] is JsonNull) &&
                (query["search"] == null || query["search"] is JsonNull))
        }
    }
}

internal data class ResolvedLibraryMovieOrder(
    val binding: LibraryIndexBinding, val library: CachedMovieLibrary,
    val sort: MovieSortMode, val filter: MovieFilterMode, val stamp: LibraryIndexStamp,
    val cards: List<LibraryMediaCard>, val generation: Long = 0,
)

internal data class ResolvedLibrarySeriesOrder(
    val binding: LibraryIndexBinding, val library: CachedSeriesLibrary,
    val sort: SeriesSortMode, val filter: SeriesFilterMode, val stamp: LibraryIndexStamp,
    val cards: List<LibraryMediaCard>, val generation: Long = 0,
)

internal fun resolveLibrarySeriesOrder(
    response: LibraryCatalogResponse, binding: LibraryIndexBinding, library: CachedSeriesLibrary,
    sort: SeriesSortMode, filter: SeriesFilterMode, backdropSize: BackdropImageSize?,
): LibraryIndexResult<ResolvedLibrarySeriesOrder> {
    if (library.accessor.distinctSeriesIdentityCount != library.accessor.seriesReferenceCount)
        return LibraryIndexResult.Failure("Cached series identities are ambiguous")
    val cards = ArrayList<LibraryMediaCard>(response.items.size)
    var missing = 0
    for (entry in response.items) {
        val series = library.accessor.seriesById(entry.media_id.id)
        if (series == null) missing++ else {
            if (series.libraryId.toUuidString() != entry.library_id) return LibraryIndexResult.Failure("Cached series belongs to a different library")
            cards += LibraryBrowseModels.seriesCard(library.library, series, backdropSize)
        }
    }
    if (missing != 0) return LibraryIndexResult.Incomplete(response.items.size, cards.size, missing)
    return LibraryIndexResult.Success(ResolvedLibrarySeriesOrder(binding, library, sort, filter, response.stamp, cards))
}

/** One identity lookup/map per response/cache generation; no sorting or mapping in a render loop. */
internal fun resolveLibraryMovieOrder(
    response: LibraryCatalogResponse, binding: LibraryIndexBinding, library: CachedMovieLibrary,
    sort: MovieSortMode, filter: MovieFilterMode, backdropSize: BackdropImageSize?,
): LibraryIndexResult<ResolvedLibraryMovieOrder> {
    if (library.accessor.distinctMovieIdentityCount != library.accessor.movieCount) return LibraryIndexResult.Failure("Cached movie identities are ambiguous")
    val cards = ArrayList<LibraryMediaCard>(response.items.size)
    var missing = 0
    for (entry in response.items) {
        val movie = library.accessor.movieById(entry.media_id.id)
        if (movie == null) missing++ else {
            if (movie.libraryId.toUuidString() != entry.library_id) return LibraryIndexResult.Failure("Cached movie belongs to a different library")
            cards += LibraryBrowseModels.movieCard(library.library, movie, backdropSize)
        }
    }
    if (missing != 0) return LibraryIndexResult.Incomplete(response.items.size, cards.size, missing)
    return LibraryIndexResult.Success(ResolvedLibraryMovieOrder(binding, library, sort, filter, response.stamp, cards))
}
