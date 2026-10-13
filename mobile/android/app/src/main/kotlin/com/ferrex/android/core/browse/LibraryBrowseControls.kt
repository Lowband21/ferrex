package com.ferrex.android.core.browse

import com.ferrex.android.core.library.LibraryInfo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal data class LibraryBrowseControlsState(
    val library: LibraryInfo? = null,
    val selection: LibraryBrowseSelection = LibraryBrowseSelection(),
    val capabilities: LibraryIndexCapabilities? = null,
    val requestedQuery: LibraryBrowseQuery? = null,
    val loading: Boolean = false,
    val error: String? = null,
    val draftError: String? = null,
    val order: ResolvedLibraryQueryIndex? = null,
    val generation: Long = 0,
) {
    val draft get() = selection.draft
    val applied get() = selection.applied
    val draftDiffers get() = draft != applied
    val allowedSortFields get() = capabilities?.availableSortFields.orEmpty().filter { library?.kind?.let(it::visibleFor) == true }
    val allowedFilterFields get() = capabilities?.availableFilterFields.orEmpty().filter { it != BrowseFilterField.MediaType }
    val unsupportedSortReasons get() = BrowseSortField.entries.filter { library?.kind?.let(it::visibleFor) == true && it !in allowedSortFields }
        .associateWith { if (capabilities == null) "Browse capabilities are not yet verified" else "This server does not advertise this sort" }
    val unsupportedFilterReasons get() = BrowseFilterField.entries.filter { it != BrowseFilterField.MediaType && it !in allowedFilterFields }
        .associateWith { if (capabilities == null) "Browse capabilities are not yet verified" else "This server does not advertise this filter" }
    val counts get() = order?.counts
    val stamp get() = order?.stamp
    val canApply get() = !loading && draftError == null && draftDiffers && capabilities?.supports(draft) == true
}

/** One foundation-owned staging owner. Leaves receive this state and pure intent callbacks. */
internal class LibraryBrowseControls(
    private val transport: LibraryIndexTransport,
    private val index: LibraryIndexController = LibraryIndexController(transport),
    private val retain: (LibraryIndexBinding, LibraryInfo, LibraryBrowseSelection) -> Unit = { _, _, _ -> },
) {
    private val lock = Any()
    private var binding: LibraryIndexBinding? = null
    private var generation = 0L
    private var closed = false
    private val mutable = MutableStateFlow(LibraryBrowseControlsState())
    val state = mutable.asStateFlow()

    fun bind(value: LibraryIndexBinding?, library: LibraryInfo?, selection: LibraryBrowseSelection = LibraryBrowseSelection()) = synchronized(lock) {
        if (closed) return@synchronized
        generation++; index.invalidate(); binding = null
        val canonical = runCatching { selection.canonical() }.getOrNull()
        if (value == null || library == null || library.id !in value.route.permittedLibraries || canonical == null) {
            mutable.value = LibraryBrowseControlsState(generation = generation,
                error = if (canonical == null) "Saved Browse controls are invalid" else null)
        } else {
            binding = value
            mutable.value = LibraryBrowseControlsState(library, canonical, generation = generation)
        }
    }

    fun editDraft(value: LibraryBrowseQuery): Boolean {
        val canonical = runCatching { value.canonical() }.getOrNull()
        synchronized(lock) {
            if (binding == null) return false
            if (canonical == null) { mutable.value = mutable.value.copy(draftError = "Browse filter bounds are invalid"); return false }
            mutable.value = mutable.value.copy(selection = mutable.value.selection.copy(draft = canonical), draftError = null)
        }
        retainSelection(); return true
    }

    fun clearFilters() = editDraft(state.value.draft.copy(genres = emptyList(), yearRange = null, ratingRange = null,
        resolutionRange = null, watchStatus = null, search = null))

    /** Foundation launches this intent; an absent applied result gets exactly one owner-controlled refresh. */
    suspend fun cancelDraft() {
        val refresh = synchronized(lock) {
            val b = binding ?: return
            val old = mutable.value
            val library = old.library ?: return
            if (old.loading) { generation++; index.invalidate() }
            val usable = old.order?.takeIf { index.admitted(it) }
            mutable.value = old.copy(selection = old.selection.copy(draft = old.applied), requestedQuery = null,
                loading = false, error = null, draftError = null, order = usable, generation = generation)
            if (usable == null) RequestIntent(b, library, old.applied, generation) else null
        }
        retainSelection()
        if (refresh != null) request(refresh)
    }

    private data class RequestIntent(val binding: LibraryIndexBinding, val library: LibraryInfo,
        val query: LibraryBrowseQuery, val generation: Long, val requiresValidDraft: Boolean = false)

    private fun intent(requiresValidDraft: Boolean = false, query: (LibraryBrowseControlsState) -> LibraryBrowseQuery) = synchronized(lock) {
        val b = binding ?: return@synchronized null
        val current = mutable.value
        if (requiresValidDraft && current.draftError != null) return@synchronized null
        RequestIntent(b, current.library ?: return@synchronized null, query(current), generation, requiresValidDraft)
    }

    suspend fun apply() { request(intent(requiresValidDraft = true) { it.draft } ?: return) }
    suspend fun refreshApplied() { request(intent { it.applied } ?: return) }

    /** Sort is immediate, but unsaved filter edits remain a draft and are not submitted with it. */
    suspend fun chooseSort(field: BrowseSortField, direction: BrowseSortDirection) {
        val query = synchronized(lock) {
            val old = mutable.value
            if (field !in old.allowedSortFields) { mutable.value = old.copy(error = "Sort is not available for this library"); return }
            mutable.value = old.copy(selection = old.selection.copy(draft = old.draft.copy(sort = field, direction = direction)))
            RequestIntent(binding ?: return, old.library ?: return, old.applied.copy(sort = field, direction = direction), generation)
        }
        retainSelection(); request(query)
    }

    private fun retainSelection() {
        val captured = synchronized(lock) {
            val b = binding ?: return
            val s = mutable.value
            Triple(b, s.library ?: return, s.selection)
        }
        if (transport.isCurrent(captured.first)) retain(captured.first, captured.second, captured.third)
    }

    private suspend fun request(intent: RequestIntent) {
        val query = intent.query
        val captured = synchronized(lock) {
            val b = intent.binding
            val library = intent.library
            if (binding != b || mutable.value.library != library || generation != intent.generation || !transport.isCurrent(b)) return
            if (intent.requiresValidDraft && mutable.value.draftError != null) return
            val token = ++generation
            mutable.value = mutable.value.copy(requestedQuery = query, loading = true, error = null, order = null, generation = token)
            Triple(b, library, token)
        }
        val (b, library, token) = captured
        fun current() = binding == b && generation == token && transport.isCurrent(b)
        val result = try {
            index.load(b, library, query) { capability -> synchronized(lock) {
                if (current()) mutable.value = mutable.value.copy(capabilities = capability)
            } }
        } catch (cancelled: CancellationException) {
            synchronized(lock) { if (binding == b && generation == token) mutable.value = mutable.value.copy(loading = false, requestedQuery = null) }
            throw cancelled
        } catch (_: Exception) { LibraryIndexResult.Failure("Browse read is unavailable") }
        val accepted = synchronized(lock) {
            if (!current()) {
                if (binding == b && generation == token) { binding = null; mutable.value = LibraryBrowseControlsState(generation = token) }
                return@synchronized false
            }
            val old = mutable.value
            mutable.value = when (result) {
                is LibraryIndexResult.Success -> old.copy(selection = old.selection.copy(applied = result.value.query),
                    order = result.value, loading = false, requestedQuery = null)
                else -> old.copy(loading = false, requestedQuery = null, error = when (result) {
                    is LibraryIndexResult.Unsupported -> result.message
                    is LibraryIndexResult.Failure -> result.message
                    is LibraryIndexResult.Preparing -> "Ferrex is preparing this library. Retry the selected library."
                    is LibraryIndexResult.Incomplete -> "Library index is incomplete"
                    else -> "Browse request was superseded"
                })
            }
            result is LibraryIndexResult.Success
        }
        if (accepted) retainSelection()
    }

    fun admitted(order: ResolvedLibraryQueryIndex) = synchronized(lock) {
        binding == order.binding && mutable.value.order == order && index.admitted(order)
    }
    fun close() = synchronized(lock) { closed = true; generation++; index.close(); binding = null; mutable.value = LibraryBrowseControlsState(generation = generation) }
}
