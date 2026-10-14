package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.*
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Finite manual programming uses Movie/Series/Episode identities, never personal source entries. */
internal enum class ChannelManualMediaKind { Movies, Series, Episodes }
internal data class ChannelManualMediaQuery(val kind: ChannelManualMediaKind, val libraryId: String,
    val seriesId: String? = null, val text: String = "", val offset: Int = 0, val limit: Int = 100) {
    fun validate(binding: ChannelBinding) {
        channelUuid(libraryId); require(libraryId in binding.route.permittedLibraries)
        require(offset >= 0 && limit in 1..250 && text.toByteArray(Charsets.UTF_8).size <= 512)
        if (kind == ChannelManualMediaKind.Episodes) channelUuid(requireNotNull(seriesId)) else require(seriesId == null)
    }
}
internal data class ChannelManualMediaOption(val key: String, val mediaId: CollectionMediaId, val libraryId: String,
    val title: String, val imageKey: ImageRequestKey? = null, val seriesId: String? = null, val seriesTitle: String? = null,
    val seasonNumber: Int? = null, val episodeNumber: Int? = null) {
    fun validate(query: ChannelManualMediaQuery) {
        require(key.isNotBlank() && libraryId == query.libraryId); channelUuid(mediaId.id)
        require(mediaId.kind == when (query.kind) {
            ChannelManualMediaKind.Movies -> "movie"; ChannelManualMediaKind.Series -> "series"; ChannelManualMediaKind.Episodes -> "episode"
        })
        if (query.kind == ChannelManualMediaKind.Episodes) {
            require(seriesId == query.seriesId && seasonNumber != null && seasonNumber >= 0 && episodeNumber != null && episodeNumber >= 0)
        }
    }
}
internal data class ChannelManualMediaPage(val binding: ChannelBinding, val query: ChannelManualMediaQuery,
    val items: List<ChannelManualMediaOption>, val matchingCount: Int, val nextOffset: Int?,
    val coverage: ChannelSourceCoverage = ChannelSourceCoverage.CachedOnly)
internal data class ChannelManualPickerKey(val binding: ChannelBinding, val formGeneration: Long, val generation: Long)
internal data class ChannelManualPickerState(val key: ChannelManualPickerKey? = null, val loading: Boolean = false,
    val page: ChannelManualMediaPage? = null, val failure: ChannelFailure? = null)

/** Existing authorized resident bundles only. Library readiness/synchronization stays Foundation-owned. */
internal class ReadOnlyChannelManualMedia(
    private val libraryState: () -> LibraryRepositoryState,
    private val authorityCurrent: (ChannelBinding) -> Boolean,
    private val io: CoroutineDispatcher,
) {
    private val reads = Mutex()
    private data class Cache(val binding: ChannelBinding, val state: LibraryRepositoryState,
        val kind: ChannelManualMediaKind, val libraryId: String, val seriesId: String?, val items: List<ChannelManualMediaOption>)
    private var cache: Cache? = null
    suspend fun read(binding: ChannelBinding, query: ChannelManualMediaQuery, refresh: Boolean): ChannelResult<ChannelManualMediaPage> {
        if (!authorityCurrent(binding)) return channelLocalFailure("channel_authority_changed")
        try { binding.validate(); query.validate(binding) } catch (_: Exception) { return channelLocalFailure("channel_source_query_invalid") }
        return try { withContext(io) {
            reads.withLock {
                if (!authorityCurrent(binding)) return@withLock failure("channel_authority_changed")
                val state = libraryState(); val scope = state.scope
                if (scope == null || scope.canonicalServerUrl != binding.origin || scope.userId != binding.route.identity.accountId ||
                    scope.authorizationKey != binding.route.grantKey || scope.authorizationEpoch != binding.route.epoch)
                    return@withLock failure("channel_source_cache_unavailable")
                val kind = if (query.kind == ChannelManualMediaKind.Movies) LibraryKind.Movies else LibraryKind.Series
                val library = state.libraries.find { it.id == query.libraryId && it.kind == kind }
                    ?: return@withLock failure("channel_source_library_unavailable")
                val cached = cache?.takeIf { !refresh && it.binding == binding && it.state === state && it.kind == query.kind &&
                    it.libraryId == query.libraryId && it.seriesId == query.seriesId }
                val options = cached?.items ?: run {
                    val items = if (query.kind == ChannelManualMediaKind.Movies) {
                        val accessor = state.movieLibraries.find { it.library.id == library.id }?.accessor
                            ?: state.movieAccessor.takeIf { state.selectedLibraryId == library.id }
                        accessor?.allMovieReferences().orEmpty().filter { it.libraryId == library.id }.map { movie ->
                            ChannelManualMediaOption("movie:${library.id}:${movie.id}", CollectionMediaId("movie", movie.id), library.id, movie.title, movie.imageKey)
                        }
                    } else {
                        val accessor = state.seriesLibraries.find { it.library.id == library.id }?.accessor
                            ?: state.seriesAccessor.takeIf { state.selectedLibraryId == library.id }
                        if (query.kind == ChannelManualMediaKind.Series) accessor?.allSeriesReferences().orEmpty().filter { it.libraryId == library.id }.map { series ->
                            ChannelManualMediaOption("series:${library.id}:${series.id}", CollectionMediaId("series", series.id), library.id, series.title, series.imageKey)
                        } else {
                            val seriesId = requireNotNull(query.seriesId)
                            accessor?.let { cachedSeries ->
                                val series = cachedSeries.findSeries(seriesId)?.takeIf { it.libraryId == library.id } ?: return@let emptyList()
                                cachedSeries.episodesForSeries(seriesId).mapNotNull { cachedSeries.findEpisode(it.id.toUuidString()) }
                                .filter { it.libraryId == library.id && it.seriesId == seriesId }.map { episode ->
                                    ChannelManualMediaOption("episode:${library.id}:${episode.id}", CollectionMediaId("episode", episode.id), library.id,
                                        episode.title, episode.imageKey, episode.seriesId, series.title, episode.seasonNumber, episode.episodeNumber)
                                }
                            } ?: emptyList()
                        }
                    }.distinctBy { it.key }
                    items.forEach { it.validate(query) }
                    cache = Cache(binding, state, query.kind, library.id, query.seriesId, items); items
                }
                if (!authorityCurrent(binding)) return@withLock failure("channel_authority_changed")
                val matching = if (query.text.isBlank()) options else options.filter { it.title.contains(query.text.trim(), ignoreCase = true) }
                val page = matching.drop(query.offset).take(query.limit); val end = query.offset.toLong() + page.size
                ChannelResult.Success(ChannelManualMediaPage(binding, query, page, matching.size, end.toInt().takeIf { end < matching.size }))
            }
        } } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { failure("channel_source_response_invalid") }
    }
    private fun failure(code: String) = ChannelResult.Failure(ChannelFailure(code, null, ChannelDelivery.ReadOnly))
}
