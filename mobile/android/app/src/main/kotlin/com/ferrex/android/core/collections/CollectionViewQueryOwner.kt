package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext

internal enum class CollectionViewOrder { SavedOrder, Query }
internal data class CollectionViewQuerySelection(val query: LibraryBrowseQuery, val mediaType: BrowseMediaType?)

internal data class CollectionViewQueryState(
    val binding: CollectionAuthoringBinding? = null,
    /** Already validated by the authoring actor. Never a filtered Save base. */
    val base: CollectionEditableSnapshot? = null,
    val order: CollectionViewOrder = CollectionViewOrder.SavedOrder,
    val appliedQuery: LibraryBrowseQuery? = null,
    val mediaType: BrowseMediaType? = null,
    val requested: CollectionViewQuerySelection? = null,
    val loading: Boolean = false,
    val error: String? = null,
    val index: CollectionViewQueryIndex? = null,
    val projection: CollectionViewProjection.Applied? = null,
    val generation: Long = 0,
)

/**
 * One retained collection-only view owner. Foundation's reader owns wire parsing and admission;
 * this owner fences application to the exact complete membership base. It never authors a command,
 * hydrates Details, or reads on bind/return. Existing controlled editor intents call apply explicitly.
 */
internal class CollectionViewQueryOwner(
    private val reader: CollectionViewQueryReader,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Default,
) {
    private val lock = Any()
    private var closed = false
    private var generation = 0L
    private val mutable = MutableStateFlow(CollectionViewQueryState())
    val state = mutable.asStateFlow()

    fun bind(binding: CollectionAuthoringBinding?, base: CollectionEditableSnapshot?) = synchronized(lock) {
        if (closed) return@synchronized
        val old = mutable.value
        if (old.binding == binding && old.base == base && binding != null && reader.isCurrent(binding.index)) return@synchronized
        val token = ++generation
        val valid = binding != null && base != null && reader.isCurrent(binding.index) && base.complete &&
            base.state.authority == binding.observationAuthority && base.observation.authority == binding.observationAuthority &&
            base.state.definition_revision == base.observation.definition_revision
        mutable.value = if (valid) CollectionViewQueryState(binding, base, generation = token)
        else CollectionViewQueryState(generation = token)
    }

    /** Root uses this before rendering; an invalidated grant or reader result cannot remain executable. */
    fun current(binding: CollectionAuthoringBinding?, base: CollectionEditableSnapshot?): CollectionViewQueryState = synchronized(lock) {
        val value = mutable.value
        if (closed || binding == null || base == null || value.binding != binding || value.base != base || !reader.isCurrent(binding.index))
            return@synchronized CollectionViewQueryState(generation = generation)
        if (value.order == CollectionViewOrder.Query && value.index != null && !reader.admitted(value.index))
            value.copy(index = null, projection = null, error = "Collection view query was superseded")
        else value
    }

    /** Restores access to every original occurrence, including restricted and unsupported kinds. No read. */
    fun showSavedOrder(binding: CollectionAuthoringBinding, base: CollectionEditableSnapshot) = synchronized(lock) {
        val old = mutable.value
        if (closed || old.binding != binding || old.base != base || !reader.isCurrent(binding.index)) return@synchronized
        mutable.value = old.copy(order = CollectionViewOrder.SavedOrder, loading = false, error = null,
            requested = null, index = null, projection = null, generation = ++generation)
    }

    suspend fun refreshApplied(binding: CollectionAuthoringBinding, base: CollectionEditableSnapshot): Boolean {
        val old = synchronized(lock) { mutable.value }
        if (old.binding != binding || old.base != base || old.order != CollectionViewOrder.Query) return false
        return apply(binding, base, old.appliedQuery ?: return false, old.mediaType)
    }

    suspend fun retryRequested(binding: CollectionAuthoringBinding, base: CollectionEditableSnapshot): Boolean {
        val old = synchronized(lock) { mutable.value }
        if (old.binding != binding || old.base != base || old.order != CollectionViewOrder.Query || old.loading) return false
        val requested = old.requested ?: return false
        return apply(binding, base, requested.query, requested.mediaType)
    }

    suspend fun apply(binding: CollectionAuthoringBinding, base: CollectionEditableSnapshot,
                      query: LibraryBrowseQuery, mediaType: BrowseMediaType?): Boolean {
        val canonical = runCatching { query.canonical() }.getOrNull() ?: return false
        if (mediaType !in setOf(null, BrowseMediaType.Movie, BrowseMediaType.Series)) return false
        val captured = synchronized(lock) {
            val old = mutable.value
            if (closed || old.binding != binding || old.base != base || !reader.isCurrent(binding.index)) return false
            val token = ++generation
            mutable.value = old.copy(order = CollectionViewOrder.Query, loading = true, error = null,
                requested = CollectionViewQuerySelection(canonical, mediaType), index = null, projection = null, generation = token)
            Triple(binding, base, token)
        }
        val (binding, base, token) = captured
        fun stillCurrent() = !closed && generation == token && mutable.value.binding == binding &&
            mutable.value.base == base && reader.isCurrent(binding.index)
        val result = try {
            reader.read(binding.index, canonical, mediaType)
        } catch (cancelled: CancellationException) {
            synchronized(lock) { if (stillCurrent()) mutable.value = mutable.value.copy(loading = false) }
            throw cancelled
        } catch (_: Exception) { LibraryIndexResult.Failure("Collection view query is unavailable") }
        if (!synchronized(lock) { stillCurrent() }) return false
        val projection = try {
            if (result is LibraryIndexResult.Success && result.value.query == canonical && result.value.mediaType == mediaType) {
                withContext(dispatcher) { projectCollectionViewQuery(binding, base, result.value, reader.admitted(result.value)) }
            } else null
        } catch (cancelled: CancellationException) {
            synchronized(lock) { if (stillCurrent()) mutable.value = mutable.value.copy(loading = false) }
            throw cancelled
        }
        return synchronized(lock) {
            if (!stillCurrent()) return@synchronized false
            val index = (result as? LibraryIndexResult.Success)?.value
            val accepted = projection is CollectionViewProjection.Applied && index != null && reader.admitted(index)
            mutable.value = if (accepted) mutable.value.copy(appliedQuery = canonical, mediaType = mediaType,
                loading = false, index = index, projection = projection as CollectionViewProjection.Applied)
            else mutable.value.copy(loading = false, error = when (result) {
                is LibraryIndexResult.Failure -> result.message
                is LibraryIndexResult.Unsupported -> result.message
                is LibraryIndexResult.Preparing -> "Ferrex is preparing the collection view. Retry the selected view."
                is LibraryIndexResult.Incomplete -> "Collection view index is incomplete"
                is LibraryIndexResult.Success -> (projection as? CollectionViewProjection.Unavailable)?.message
                    ?: "Collection view query was superseded"
            })
            accepted
        }
    }

    fun close() = synchronized(lock) {
        closed = true
        mutable.value = CollectionViewQueryState(generation = ++generation)
    }
}
