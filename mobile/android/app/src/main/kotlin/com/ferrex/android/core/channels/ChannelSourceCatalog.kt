package com.ferrex.android.core.channels

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.*
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal enum class ChannelSourceCatalogKind { Collections, Series }
internal enum class ChannelSourceCoverage { CompleteDirectory, CachedOnly }
internal data class ChannelSourceQuery(val kind: ChannelSourceCatalogKind, val libraryId: String? = null,
    val text: String = "", val offset: Int = 0, val limit: Int = 100) {
    fun validate(binding: ChannelBinding) {
        require(offset >= 0 && limit in 1..250 && text.toByteArray(Charsets.UTF_8).size <= 512)
        if (kind == ChannelSourceCatalogKind.Series) { channelUuid(requireNotNull(libraryId)); require(libraryId in binding.route.permittedLibraries) }
        else require(libraryId == null)
    }
}
internal data class ChannelSourceOption(val key: String, val reference: PersonalSource, val title: String,
    val libraryId: String? = null, val collectionRevision: Long? = null, val posterId: String? = null,
    val collectionArtwork: CollectionArtwork? = null, val canonicalSeries: CanonicalSeriesKey? = null) {
    val followTarget: ChannelFollowTarget? get() {
        val media = (reference as? PersonalSource.Series)?.media_id ?: return null
        return ChannelFollowTarget(media, canonicalSeries ?: return null).takeIf { runCatching { it.validate() }.isSuccess }
    }
}
internal data class ChannelSourcePage(val binding: ChannelBinding, val query: ChannelSourceQuery, val items: List<ChannelSourceOption>,
    val matchingCount: Int, val nextOffset: Int?, val coverage: ChannelSourceCoverage)
internal interface ChannelSourceReader {
    suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean = false): ChannelResult<ChannelSourcePage>
    suspend fun readManualMedia(binding: ChannelBinding, query: ChannelManualMediaQuery, refresh: Boolean = false): ChannelResult<ChannelManualMediaPage> =
        ChannelResult.Failure(ChannelFailure("channel_manual_source_catalog_unavailable", null, ChannelDelivery.ReadOnly))
}

/** Read-only catalogue over the collection directory and the existing repository's admitted series.
 * Foundation prepares a missing library before projection; no second cache or Details owner lives here.
 */
internal class ReadOnlyChannelSources(
    private val collections: CollectionTransport,
    private val libraryState: () -> LibraryRepositoryState,
    private val authorityCurrent: (ChannelBinding) -> Boolean,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val prepareSeries: suspend (ChannelBinding, String) -> ChannelResult<LibraryRepositoryState> = { _, _ ->
        ChannelResult.Failure(ChannelFailure("channel_source_cache_unavailable", null, ChannelDelivery.ReadOnly))
    },
    private val preparationTimeoutMillis: Long = 10_000,
) : ChannelSourceReader {
    private val manual = ReadOnlyChannelManualMedia(libraryState, authorityCurrent, io)
    override suspend fun readManualMedia(binding: ChannelBinding, query: ChannelManualMediaQuery, refresh: Boolean) = manual.read(binding, query, refresh)
    private val reads = Mutex()
    private var collectionBinding: ChannelBinding? = null
    private var collectionOptions: List<ChannelSourceOption>? = null
    private var seriesBinding: ChannelBinding? = null
    private var seriesState: LibraryRepositoryState? = null
    private var seriesLibrary: String? = null
    private var seriesOptions: List<ChannelSourceOption>? = null
    override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> {
        if (!authorityCurrent(binding)) return channelLocalFailure("channel_authority_changed")
        try { binding.validate(); query.validate(binding) } catch (_: Exception) { return channelLocalFailure("channel_source_query_invalid") }
        return try { withContext(io) {
            reads.withLock {
                if (!authorityCurrent(binding)) return@withLock channelLocalFailure("channel_authority_changed")
                val options: List<ChannelSourceOption> = when (query.kind) {
                    ChannelSourceCatalogKind.Collections -> {
                        val cached = collectionOptions.takeIf { !refresh && collectionBinding == binding }
                        if (cached != null) cached else {
                            val authority = CollectionAuthority(binding.origin, binding.route.identity.accountId, binding.route.sessionKey,
                                binding.route.grantKey, binding.route.epoch)
                            when (val result = collections.directory(authority)) {
                                is ApiResult.Success -> {
                                    if (!authorityCurrent(binding)) return@withLock readFailure("channel_authority_changed")
                                    val value = try {
                                        require(result.data.map { it.identity.id }.distinct().size == result.data.size)
                                        result.data.filter { row ->
                                            row.owner.type == "user" && row.kind != "system" && row.timestamps?.archivedAt == null &&
                                                (row.visibility in setOf("public", "shared") ||
                                                    row.visibility == "private" && row.owner.userId == authority.userId)
                                        }.map { collection ->
                                            channelUuid(collection.identity.id); require(collection.version.revision >= 0 && collection.title.isNotBlank())
                                            ChannelSourceOption("collection:${collection.identity.id}", PersonalSource.Collection(collection.identity.id), collection.title,
                                                collectionRevision = collection.version.revision, collectionArtwork = collection.artwork)
                                        }
                                    } catch (_: Exception) { return@withLock readFailure("channel_source_response_invalid") }
                                    collectionBinding = binding; collectionOptions = value; value
                                }
                                else -> return@withLock readFailure(when (result) {
                                    is ApiResult.HttpError -> when (result.code) { 401 -> "channel_authentication_required"; 403 -> "channel_access_denied"; else -> "channel_source_catalog_unavailable" }
                                    else -> "channel_source_catalog_unavailable"
                                }, (result as? ApiResult.HttpError)?.code)
                            }
                        }
                    }
                    ChannelSourceCatalogKind.Series -> {
                        var state = libraryState()
                        if (!cacheMatches(binding, state))
                            return@withLock readFailure("channel_source_cache_unavailable")
                        val library = state.libraries.firstOrNull { it.id == query.libraryId && it.kind == LibraryKind.Series }
                            ?: return@withLock readFailure("channel_source_library_unavailable")
                        var accessor = state.seriesAccessor(library.id)
                        var preparedEmpty = false
                        val memoCurrent = !refresh && seriesBinding == binding && seriesState === state && seriesLibrary == library.id && seriesOptions != null
                        if (!memoCurrent && (refresh || accessor == null || state.selectedLibraryId == library.id && state.freshness == LibraryFreshness.Syncing)) {
                            val prepared = withTimeoutOrNull(preparationTimeoutMillis) { prepareSeries(binding, library.id) }
                                ?: return@withLock readFailure("channel_source_cache_loading_timeout")
                            when (prepared) {
                                is ChannelResult.Failure -> return@withLock prepared
                                is ChannelResult.Success -> {
                                    state = libraryState()
                                    if (!authorityCurrent(binding) || !cacheMatches(binding, state))
                                        return@withLock readFailure("channel_authority_changed")
                                    if (state != prepared.value || state.libraries.none { it.id == library.id && it.kind == LibraryKind.Series })
                                        return@withLock readFailure("channel_source_cache_changed")
                                    accessor = state.seriesAccessor(library.id)
                                    preparedEmpty = state.selectedLibraryId == library.id && state.freshness == LibraryFreshness.Empty
                                }
                            }
                        }
                        if (accessor == null && !preparedEmpty && !memoCurrent) return@withLock readFailure("channel_source_cache_unavailable")
                        val cached = seriesOptions.takeIf { !refresh && seriesBinding == binding && seriesState === state && seriesLibrary == library.id }
                        if (cached != null) cached else {
                            val value = accessor?.allSeriesReferences().orEmpty().filter { it.libraryId == library.id }.map { series ->
                                ChannelSourceOption("series:${library.id}:${series.id}", PersonalSource.Series(CollectionMediaId("series", series.id)), series.title,
                                    library.id, posterId = series.imageKey?.iid,
                                    canonicalSeries = accessor?.seriesById(series.id)?.takeIf {
                                        it.id.toUuidString() == series.id && it.libraryId.toUuidString() == library.id
                                    }?.tmdbId?.toLong()?.takeIf { it > 0 }?.let { CanonicalSeriesKey("tmdb", it) })
                            }.distinctBy { it.key }
                            if (value.isEmpty() && state.selectedLibraryId == library.id && state.freshness != LibraryFreshness.Empty &&
                                state.freshness !is LibraryFreshness.Fresh)
                                return@withLock readFailure("channel_source_cache_unavailable")
                            seriesBinding = binding; seriesState = state; seriesLibrary = library.id; seriesOptions = value; value
                        }
                    }
                }
                if (!authorityCurrent(binding)) return@withLock readFailure("channel_authority_changed")
                if (query.kind == ChannelSourceCatalogKind.Series) {
                    val currentState = libraryState()
                    if (!cacheMatches(binding, currentState)) return@withLock readFailure("channel_authority_changed")
                    if (seriesState !== currentState) return@withLock readFailure("channel_source_cache_changed")
                }
                val matching = if (query.text.isBlank()) options else options.filter { it.title.contains(query.text.trim(), ignoreCase = true) }
                val page = matching.drop(query.offset).take(query.limit)
                val end = query.offset.toLong() + page.size
                ChannelResult.Success(ChannelSourcePage(binding, query, page, matching.size, end.toInt().takeIf { end < matching.size },
                    if (query.kind == ChannelSourceCatalogKind.Collections) ChannelSourceCoverage.CompleteDirectory else ChannelSourceCoverage.CachedOnly))
            }
        } } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { readFailure("channel_source_response_invalid") }
    }
    private fun cacheMatches(binding: ChannelBinding, state: LibraryRepositoryState): Boolean = state.scope?.let { cache ->
        ContentAccessAuthority.isCurrent(cache) && cache.canonicalServerUrl == binding.origin && cache.userId == binding.route.identity.accountId &&
            cache.authorizationKey == binding.route.grantKey && cache.authorizationEpoch == binding.route.epoch
    } == true
    private fun LibraryRepositoryState.seriesAccessor(libraryId: String): SeriesLibraryAccessor? =
        seriesLibraries.find { it.library.id == libraryId }?.accessor ?: seriesAccessor.takeIf { selectedLibraryId == libraryId }
    private fun readFailure(code: String, status: Int? = null) = ChannelResult.Failure(ChannelFailure(code, status, ChannelDelivery.ReadOnly))
}
