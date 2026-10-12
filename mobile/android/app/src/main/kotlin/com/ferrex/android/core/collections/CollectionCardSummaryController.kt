package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal data class MediaCardBinding(val authority: CollectionAuthority, val surfaceKey: String, val revision: Long)
internal data class MediaCardState(
    val binding: MediaCardBinding? = null,
    val cards: Map<CollectionMediaId, CollectionCardSummary> = emptyMap(),
    val loading: Boolean = false,
    val error: String? = null,
)

/** Viewport-only presentation cache. Failed identities remain missing and can be explicitly retried. */
internal class MediaCardSummaryController(
    private val resolver: CollectionOccurrenceResolver,
    private val isCurrent: (MediaCardBinding) -> Boolean,
) {
    private val lock = Any()
    private val mutable = MutableStateFlow(MediaCardState())
    val state = mutable.asStateFlow()
    private var generation = 0L
    private var closed = false
    fun close() = synchronized(lock) { closed = true; generation++; mutable.value = MediaCardState() }
    fun bind(binding: MediaCardBinding?) = synchronized(lock) {
        if (!closed && mutable.value.binding != binding) {
            generation++
            mutable.value = MediaCardState(binding)
        }
    }
    suspend fun load(binding: MediaCardBinding, demand: List<CollectionMediaId>) {
        val (token, missing) = synchronized(lock) {
            if (closed || !isCurrent(binding)) return
            bind(binding)
            val missing = demand.distinct().filter { it.kind in setOf("movie", "series") && it !in mutable.value.cards }.take(50)
            if (missing.isEmpty()) return
            val token = ++generation
            mutable.value = mutable.value.copy(loading = true, error = null)
            token to missing
        }
        val result = try { resolver.resolveCards(binding.authority, missing) }
        catch (cancelled: CancellationException) {
            synchronized(lock) { if (generation == token) mutable.value = mutable.value.copy(loading = false) }
            throw cancelled
        }
        synchronized(lock) {
            if (closed || generation != token || mutable.value.binding != binding || !isCurrent(binding)) return
            if (result is ApiResult.Success) {
                val retained = LinkedHashMap(mutable.value.cards)
                result.data.forEach { retained[it.media_id] = it }
                while (retained.size > 256) retained.remove(retained.keys.first())
                mutable.value = mutable.value.copy(cards = retained, loading = false, error = null)
            } else {
                mutable.value = mutable.value.copy(loading = false, error = "Couldn't load artwork and summaries. Refresh to retry.")
            }
        }
    }
}
