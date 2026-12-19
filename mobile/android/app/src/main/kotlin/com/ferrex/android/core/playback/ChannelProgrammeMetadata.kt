package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.detail.DetailLoadResult
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withTimeoutOrNull

/** The visit contains admitted Current/Next identities, not playback permission or an engine directive. */
internal data class ProgrammeMetadataDemand(val binding: ChannelBinding, val visit: Any, val media: List<CollectionMediaId>)

/** Bounded read-only presentation hydration. The caller collects distinct admitted demands, never our revisions. */
internal class ChannelProgrammeMetadata(
    private val resolve: suspend (ChannelBinding, CollectionMediaId) -> ApiResult<DetailLoadResult>,
    private val current: (ProgrammeMetadataDemand) -> Boolean,
    private val hasLocalIdentity: (ChannelBinding, CollectionMediaId) -> Boolean = { _, _ -> false },
) {
    private var demand: ProgrammeMetadataDemand? = null
    private var generation = 0L
    private var closed = false
    private val cache = linkedMapOf<CollectionMediaId, DetailLoadResult>()
    private val mutableRevision = MutableStateFlow(0L)
    val revisions = mutableRevision.asStateFlow()

    fun read(binding: ChannelBinding, media: CollectionMediaId): DetailLoadResult? {
        val captured = demand ?: return null
        val detail = cache[media] ?: return null
        return detail.takeIf { !closed && captured.binding == binding && media in captured.media && current(captured) }
    }

    suspend fun load(next: ProgrammeMetadataDemand?) {
        if (closed || next == demand) return
        val token = ++generation
        if (next?.binding != demand?.binding) cache.clear()
        demand = next
        if (next == null || !current(next)) return
        val missing = next.media.distinct().take(24).filter {
            it !in cache && (it.kind == "movie" || it.kind == "episode") && !hasLocalIdentity(next.binding, it)
        }
        val permits = Semaphore(3)
        coroutineScope {
            missing.map { media -> async {
                permits.withPermit {
                    if (closed || token != generation || !current(next)) return@withPermit
                    val result = try { withTimeoutOrNull(5_000) { resolve(next.binding, media) } }
                    catch (cancelled: CancellationException) { throw cancelled }
                    catch (_: Exception) { null }
                    if (closed || token != generation || demand != next || !current(next)) return@withPermit
                    val detail = (result as? ApiResult.Success)?.data ?: return@withPermit
                    val owner = when (detail) {
                        is DetailLoadResult.Movie -> detail.detail.libraryId
                        is DetailLoadResult.Episode -> detail.detail.libraryId
                        else -> return@withPermit
                    }
                    if (detail.route.mediaId != media.id || detail.route.mediaType.routeValue != media.kind ||
                        owner !in next.binding.route.permittedLibraries) return@withPermit
                    cache[media] = detail
                    while (cache.size > 128) cache.remove(cache.keys.first())
                    mutableRevision.value++
                }
            } }.awaitAll()
        }
    }

    fun close() { closed = true; generation++; demand = null; cache.clear() }
}
