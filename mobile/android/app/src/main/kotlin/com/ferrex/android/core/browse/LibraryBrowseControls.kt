package com.ferrex.android.core.browse

import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Foundation supplies scoped callbacks; leaves hold no parser, coroutine or query owner. */
internal data class LibraryBrowseControlsCallbacks(
    val onDraftChange: (LibraryBrowseQuery) -> Unit,
    val onInput: (BrowseDraftInputIntent) -> Unit,
    val onApply: () -> Unit,
    val onCancel: () -> Unit,
    val onClearFilters: () -> Unit,
)

internal data class CollectionBrowseDisplayScope(val collectionId: String, val title: String, val mediaType: BrowseMediaType?) {
    fun sortVisible(field: BrowseSortField) = when (mediaType) {
        BrowseMediaType.Movie -> field.visibleFor(LibraryKind.Movies)
        BrowseMediaType.Series -> field.visibleFor(LibraryKind.Series)
        null -> field.visibleFor(LibraryKind.Movies) && field.visibleFor(LibraryKind.Series)
        else -> false
    }
    val genres get() = when (mediaType) {
        BrowseMediaType.Movie -> BrowseGenre.forKind(LibraryKind.Movies)
        BrowseMediaType.Series -> BrowseGenre.forKind(LibraryKind.Series)
        null -> (BrowseGenre.forKind(LibraryKind.Movies) + BrowseGenre.forKind(LibraryKind.Series)).distinct()
        else -> emptyList()
    }
}
internal data class LibraryBrowseControlsState(
    val library: LibraryInfo? = null,
    val selection: LibraryBrowseSelection = LibraryBrowseSelection(),
    val capabilities: LibraryIndexCapabilities? = null,
    val requestedQuery: LibraryBrowseQuery? = null,
    val loading: Boolean = false,
    val error: String? = null,
    val draftError: String? = null,
    val inputErrors: Map<BrowseInputField, String> = emptyMap(),
    val order: ResolvedLibraryQueryIndex? = null,
    val generation: Long = 0,
    val collection: CollectionBrowseDisplayScope? = null,
    val collectionQueryApplied: Boolean = false,
) {
    val draft get() = selection.draft
    val applied get() = selection.applied
    val inputs get() = selection.inputs ?: LibraryBrowseDraftInputs.from(draft)
    val ratingChoices get() = LibraryBrowseQuery.parentalRatingChoices
    val genreChoices get() = collection?.genres ?: BrowseGenre.forKind(library?.kind)
    val draftDiffers get() = draft != applied || draftError != null
    val allowedSortFields get() = (if (collection != null) capabilities?.availableCollectionSortFields else capabilities?.availableSortFields)
        .orEmpty().filter { collection?.sortVisible(it) ?: (library?.kind?.let(it::visibleFor) == true) }
    val allowedFilterFields get() = (if (collection != null) capabilities?.availableCollectionFilterFields else capabilities?.availableFilterFields)
        .orEmpty().filter { it != BrowseFilterField.MediaType }
    val unsupportedSortReasons get() = BrowseSortField.entries.filter { (collection?.sortVisible(it) ?: (library?.kind?.let(it::visibleFor) == true)) && it !in allowedSortFields }
        .associateWith { if (capabilities == null) "Browse capabilities are not yet verified" else "This server does not advertise this sort" }
    val unsupportedFilterReasons get() = BrowseFilterField.entries.filter { it != BrowseFilterField.MediaType && it !in allowedFilterFields }
        .associateWith { if (capabilities == null) "Browse capabilities are not yet verified" else "This server does not advertise this filter" }
    val counts get() = order?.counts
    val stamp get() = order?.stamp
    val canApply get() = !loading && draftError == null && (draftDiffers || (collection != null && !collectionQueryApplied)) &&
        (if (collection != null) capabilities?.supportsAllForCollection(draft) else capabilities?.supports(draft)) == true
}

/** One foundation-owned staging owner. Leaves receive this state and pure intent callbacks. */
internal class LibraryBrowseControls(
    private val transport: LibraryIndexTransport,
    private val index: LibraryIndexController? = LibraryIndexController(transport),
    private val prepare: suspend (ResolvedLibraryQueryIndex) -> LibraryIndexResult<Unit> = { LibraryIndexResult.Success(Unit) },
    private val retain: (LibraryIndexBinding, LibraryInfo, LibraryBrowseSelection) -> Unit = { _, _, _ -> },
    private val retainCollection: (LibraryIndexBinding, CollectionBrowseDisplayScope, LibraryBrowseSelection) -> Unit = { _, _, _ -> },
) {
    companion object {
        /** Staging only; collection reads remain with the existing CollectionViewQueryReader. */
        fun forCollection(transport: LibraryIndexTransport,
                          retain: (LibraryIndexBinding, CollectionBrowseDisplayScope, LibraryBrowseSelection) -> Unit = { _, _, _ -> }) =
            LibraryBrowseControls(transport, index = null, retainCollection = retain)
    }
    private val lock = Any()
    private var binding: LibraryIndexBinding? = null
    private var generation = 0L
    private var closed = false
    private val mutable = MutableStateFlow(LibraryBrowseControlsState())
    val state = mutable.asStateFlow()

    fun bind(value: LibraryIndexBinding?, library: LibraryInfo?, selection: LibraryBrowseSelection = LibraryBrowseSelection()) = synchronized(lock) {
        if (closed) return@synchronized
        generation++; index?.invalidate(); binding = null
        val canonical = runCatching { selection.canonical() }.getOrNull()
        if (value == null || library == null || library.id !in value.route.permittedLibraries || canonical == null) {
            mutable.value = LibraryBrowseControlsState(generation = generation,
                error = if (canonical == null) "Saved Browse controls are invalid" else null)
        } else {
            binding = value
            val parsed = canonical.inputs?.parse(canonical.draft)
            mutable.value = LibraryBrowseControlsState(library, canonical.copy(draft = parsed?.query ?: canonical.draft),
                draftError = parsed?.errors?.values?.firstOrNull(), inputErrors = parsed?.errors.orEmpty(), generation = generation)
        }
    }

    fun bindCollection(value: LibraryIndexBinding?, display: CollectionBrowseDisplayScope?, selection: LibraryBrowseSelection = LibraryBrowseSelection(), queryApplied: Boolean = false) = synchronized(lock) {
        if (closed) return@synchronized
        generation++; binding = null
        val canonical = runCatching { selection.canonical() }.getOrNull()
        if (value == null || display == null || display.mediaType !in setOf(null, BrowseMediaType.Movie, BrowseMediaType.Series) ||
            canonical == null || !transport.isCurrent(value)) mutable.value = LibraryBrowseControlsState(generation = generation)
        else {
            binding = value
            val parsed = canonical.inputs?.parse(canonical.draft)
            mutable.value = LibraryBrowseControlsState(selection = canonical.copy(draft = parsed?.query ?: canonical.draft),
                collection = display, draftError = parsed?.errors?.values?.firstOrNull(), inputErrors = parsed?.errors.orEmpty(), generation = generation)
            mutable.value = mutable.value.copy(collectionQueryApplied = queryApplied)
        }
    }
    fun collectionBound(value: LibraryIndexBinding, display: CollectionBrowseDisplayScope) = synchronized(lock) {
        !closed && binding == value && state.value.collection == display && transport.isCurrent(value)
    }
    fun adoptCollectionCapabilities(value: LibraryIndexBinding, display: CollectionBrowseDisplayScope, visit: Long, capabilities: LibraryIndexCapabilities): Boolean = synchronized(lock) {
        if (!collectionBound(value, display) || generation != visit) return@synchronized false
        mutable.value = state.value.copy(capabilities = capabilities)
        true
    }
    fun adoptCollectionApplied(value: LibraryIndexBinding, display: CollectionBrowseDisplayScope, query: LibraryBrowseQuery): Boolean {
        synchronized(lock) {
            if (!collectionBound(value, display)) return false
            val canonical = runCatching { query.canonical() }.getOrNull() ?: return false
            mutable.value = state.value.copy(selection = state.value.selection.copy(applied = canonical, draft = canonical, inputs = null),
                requestedQuery = null, loading = false, error = null, draftError = null, inputErrors = emptyMap(), collectionQueryApplied = true)
        }
        retainSelection(); return true
    }
    fun cancelCollectionDraft(value: LibraryIndexBinding, display: CollectionBrowseDisplayScope): Boolean {
        synchronized(lock) {
            if (!collectionBound(value, display)) return false
            val old = state.value
            mutable.value = old.copy(selection = old.selection.copy(draft = old.applied, inputs = null), draftError = null, inputErrors = emptyMap())
        }
        retainSelection(); return true
    }

    fun editDraft(value: LibraryBrowseQuery) = replaceDraft(value, preserveInputs = true)
    private fun replaceDraft(value: LibraryBrowseQuery, preserveInputs: Boolean): Boolean {
        val canonical = runCatching { value.canonical() }.getOrNull()
        synchronized(lock) {
            if (binding == null) return false
            if (canonical == null) { mutable.value = mutable.value.copy(draftError = "Browse filter bounds are invalid"); return false }
            val old = mutable.value
            val inputs = if (preserveInputs) old.selection.inputs?.mergeTypedChanges(old.draft, canonical) else null
            val parsed = inputs?.parse(canonical)
            mutable.value = old.copy(selection = old.selection.copy(draft = parsed?.query ?: canonical, inputs = inputs),
                draftError = parsed?.errors?.values?.firstOrNull(), inputErrors = parsed?.errors.orEmpty())
        }
        retainSelection(); return true
    }

    /** Leaves edit controlled text here; only a complete parse replaces the valid typed draft. */
    fun editInput(intent: BrowseDraftInputIntent): Boolean = when (intent) {
        is BrowseDraftInputIntent.Text -> editInput(intent.field, intent.value)
        is BrowseDraftInputIntent.Watch -> selectWatch(intent.choice)
    }
    fun editInput(field: BrowseInputField, value: String) = changeInputs { it.edit(field, value) }
    fun selectWatch(choice: BrowseWatchChoice) = changeInputs { it.copy(watch = choice) }
    private fun changeInputs(update: (LibraryBrowseDraftInputs) -> LibraryBrowseDraftInputs): Boolean {
        synchronized(lock) {
            if (binding == null) return false
            val old = mutable.value
            val inputs = update(old.inputs)
            val parsed = inputs.parse(old.draft)
            mutable.value = old.copy(selection = old.selection.copy(draft = parsed.query ?: old.draft, inputs = inputs),
                draftError = parsed.errors.values.firstOrNull(), inputErrors = parsed.errors)
        }
        retainSelection(); return true
    }

    /** Staged non-text edits preserve incomplete text and its Apply block. */
    fun stageSort(field: BrowseSortField, direction: BrowseSortDirection): Boolean {
        synchronized(lock) {
            val old = mutable.value
            if (binding == null || field !in old.allowedSortFields) return false
            mutable.value = old.copy(selection = old.selection.copy(draft = old.draft.copy(sort = field, direction = direction)))
        }
        retainSelection(); return true
    }

    fun toggleGenre(genre: BrowseGenre): Boolean {
        synchronized(lock) {
            val old = mutable.value
            if (binding == null || genre !in old.genreChoices) return false
            val genres = if (genre.queryName in old.draft.genres) old.draft.genres - genre.queryName else old.draft.genres + genre.queryName
            val draft = runCatching { old.draft.copy(genres = genres).canonical() }.getOrNull()
            if (draft == null) { mutable.value = old.copy(draftError = "Browse genre bounds are invalid"); return false }
            mutable.value = old.copy(selection = old.selection.copy(draft = draft))
        }
        retainSelection(); return true
    }

    fun clearFilters() = replaceDraft(state.value.draft.copy(genres = emptyList(), contentRatings = emptyList(), yearRange = null, ratingRange = null,
        resolutionRange = null, watchStatus = null, search = null), preserveInputs = false)

    /** Foundation launches this intent; an absent applied result gets exactly one owner-controlled refresh. */
    suspend fun cancelDraft() {
        val refresh = synchronized(lock) {
            val b = binding ?: return
            val old = mutable.value
            val library = old.library ?: return
            if (old.loading) { generation++; index?.invalidate() }
            val usable = old.order?.takeIf { index?.admitted(it) == true }
            mutable.value = old.copy(selection = old.selection.copy(draft = old.applied, inputs = null), requestedQuery = null,
                loading = false, error = null, draftError = null, inputErrors = emptyMap(), order = usable, generation = generation)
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
        synchronized(lock) {
            val value = binding ?: return
            val old = state.value
            old.collection?.let { if (transport.isCurrent(value)) retainCollection(value, it, old.selection); return }
        }
        val captured = synchronized(lock) {
            val b = binding ?: return
            val s = mutable.value
            Triple(b, s.library ?: return, s.selection)
        }
        if (transport.isCurrent(captured.first)) retain(captured.first, captured.second, captured.third)
    }

    private suspend fun request(intent: RequestIntent) {
        val index = index ?: return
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
            val loaded = index.load(b, library, query) { capability -> synchronized(lock) {
                if (current()) mutable.value = mutable.value.copy(capabilities = capability)
            } }
            if (loaded is LibraryIndexResult.Success) when (val prepared = prepare(loaded.value)) {
                is LibraryIndexResult.Success -> loaded
                is LibraryIndexResult.Failure -> prepared
                is LibraryIndexResult.Unsupported -> prepared
                is LibraryIndexResult.Preparing -> prepared
                is LibraryIndexResult.Incomplete -> prepared
            } else loaded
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
        binding == order.binding && mutable.value.order == order && index?.admitted(order) == true
    }
    fun isBound(value: LibraryIndexBinding, libraryId: String) = synchronized(lock) {
        !closed && binding == value && mutable.value.library?.id == libraryId && transport.isCurrent(value)
    }
    fun close() = synchronized(lock) { closed = true; generation++; index?.close(); binding = null; mutable.value = LibraryBrowseControlsState(generation = generation) }
}
